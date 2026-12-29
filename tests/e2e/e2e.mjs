import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { chromium } from "playwright-core";

const repoRoot = path.resolve(import.meta.dirname, "..", "..");
const frontendDist = path.join(repoRoot, "frontend", "dist");
const expectedAppVersion = JSON.parse(
  fs.readFileSync(path.join(repoRoot, "frontend", "package.json"), "utf8")
).version;
const screenshotDir =
  process.env.VELOWAY_SCREENSHOT_DIR ||
  path.join(repoRoot, "tests", "e2e", "screenshots");
fs.mkdirSync(screenshotDir, { recursive: true });

const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "veloway-e2e-"));
const mockVideoDir = fs.mkdtempSync(path.join(os.tmpdir(), "veloway-mock-video-"));
const mockVideoPath = path.join(mockVideoDir, "test-ride.mp4");
const port = 3864;
const baseUrl = `http://127.0.0.1:${port}`;

function findHeadlessChrome() {
  const candidates = [
    process.env.PLAYWRIGHT_CHROME_PATH,
    "/home/thibault/.cache/ms-playwright/chromium-1243/chrome-linux64/chrome",
    "/home/thibault/.cache/ms-playwright/chromium_headless_shell-1243/chrome-headless-shell-linux64/chrome-headless-shell",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/usr/bin/google-chrome",
  ].filter(Boolean);
  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) {
      return candidate;
    }
  }
  return undefined;
}

function generateMockMp4(outputPath) {
  execFileSync(
    "ffmpeg",
    [
      "-y",
      "-f",
      "lavfi",
      "-i",
      "testsrc2=duration=30:size=1280x720:rate=30",
      "-c:v",
      "libx264",
      "-pix_fmt",
      "yuv420p",
      "-movflags",
      "+faststart",
      outputPath,
    ],
    { stdio: "pipe" }
  );
  const stat = fs.statSync(outputPath);
  assert(stat.size > 10000, `Generated mock MP4 is unexpectedly small: ${stat.size}B`);
}

async function waitForServer(url, timeoutMs = 60000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(`${url}/api/routes`);
      if (res.ok) {
        return;
      }
    } catch {}
    await new Promise((r) => setTimeout(r, 400));
  }
  throw new Error(`Server at ${url} did not become ready in ${timeoutMs}ms`);
}

generateMockMp4(mockVideoPath);
const mockVideoBuffer = fs.readFileSync(mockVideoPath);

const serverProc = spawn(
  path.join(repoRoot, "target", "debug", "veloway-cli"),
  [
    "serve",
    "--host",
    "127.0.0.1",
    "--port",
    String(port),
    "--data-dir",
    dataDir,
    "--simulator",
    "--no-preload",
    "--static-dir",
    frontendDist,
  ],
  {
    cwd: repoRoot,
    stdio: ["ignore", "pipe", "pipe"],
  }
);

let browser;
let homyServer;
let mockVideoServer;
try {
  let mockVideoDownloads = 0;
  let mockSlowVideoDownloads = 0;
  mockVideoServer = http.createServer((req, res) => {
    if (
      (req.url === "/test-ride.mp4" || req.url === "/slow-ride.mp4") &&
      (req.method === "GET" || req.method === "HEAD")
    ) {
      const isSlow = req.url === "/slow-ride.mp4";
      const totalSize = mockVideoBuffer.length;
      const rangeHeader = req.headers.range;
      if (req.method === "GET") {
        if (isSlow) {
          mockSlowVideoDownloads += 1;
        } else {
          mockVideoDownloads += 1;
        }
      }
      let slice = mockVideoBuffer;
      let statusCode = 200;
      const headers = {
        "Content-Type": "video/mp4",
        "Accept-Ranges": "bytes",
      };
      if (rangeHeader && rangeHeader.startsWith("bytes=")) {
        const parts = rangeHeader.replace("bytes=", "").split("-");
        const start = Number.parseInt(parts[0], 10);
        const end = parts[1] ? Number.parseInt(parts[1], 10) : totalSize - 1;
        const clampedStart = Number.isFinite(start) ? Math.max(0, start) : 0;
        const clampedEnd = Number.isFinite(end) ? Math.min(totalSize - 1, end) : totalSize - 1;
        slice = mockVideoBuffer.subarray(clampedStart, clampedEnd + 1);
        statusCode = 206;
        headers["Content-Range"] = `bytes ${clampedStart}-${clampedEnd}/${totalSize}`;
      }
      headers["Content-Length"] = String(slice.length);
      res.writeHead(statusCode, headers);
      if (req.method === "HEAD") {
        res.end();
        return;
      }
      if (!isSlow) {
        res.end(slice);
        return;
      }
      const chunkSize = Math.max(8192, Math.min(65536, Math.floor(slice.length / 40)));
      let offset = 0;
      let timer = null;
      const cleanup = () => {
        if (timer !== null) {
          clearTimeout(timer);
          timer = null;
        }
      };
      const sendNextChunk = () => {
        if (res.destroyed || res.writableEnded) {
          cleanup();
          return;
        }
        if (offset >= slice.length) {
          cleanup();
          res.end();
          return;
        }
        const nextEnd = Math.min(slice.length, offset + chunkSize);
        const chunk = slice.subarray(offset, nextEnd);
        offset = nextEnd;
        res.write(chunk);
        if (offset >= slice.length) {
          cleanup();
          res.end();
          return;
        }
        timer = setTimeout(sendNextChunk, 150);
      };
      req.on("close", cleanup);
      res.on("close", cleanup);
      res.on("error", cleanup);
      sendNextChunk();
      return;
    }
    res.writeHead(404, { "Content-Type": "text/plain" });
    res.end("Not found");
  });
  await new Promise((resolve) => mockVideoServer.listen(0, "127.0.0.1", resolve));
  const mockVideoAddress = mockVideoServer.address();
  const mockVideoUrl = `http://127.0.0.1:${mockVideoAddress.port}/test-ride.mp4`;
  const mockSlowVideoUrl = `http://127.0.0.1:${mockVideoAddress.port}/slow-ride.mp4`;
  console.log(`MOCK_VIDEO_SERVER_OK: ${mockVideoUrl} (${mockVideoBuffer.length}B)`);

  const homyReceived = [];
  homyServer = http.createServer((req, res) => {
    const chunks = [];
    req.on("data", (chunk) => chunks.push(chunk));
    req.on("end", () => {
      const rawBody = Buffer.concat(chunks).toString("utf8");
      if (req.method === "POST" && req.url === "/v1/telemetry") {
        const auth = req.headers.authorization || "";
        if (auth !== "Bearer e2e-homy-token") {
          res.writeHead(401, { "Content-Type": "application/json" });
          res.end(JSON.stringify({ error: "unauthorized" }));
          return;
        }
        let parsed = null;
        try {
          parsed = JSON.parse(rawBody);
        } catch {}
        homyReceived.push({ auth, body: parsed, raw: rawBody });
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ ok: true }));
        return;
      }
      res.writeHead(404, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ error: "not_found" }));
    });
  });
  await new Promise((resolve) => homyServer.listen(0, "127.0.0.1", resolve));
  const homyAddress = homyServer.address();
  const homyIngestUrl = `http://127.0.0.1:${homyAddress.port}/v1/telemetry`;

  await waitForServer(baseUrl);

  const sysCaps = await fetch(`${baseUrl}/api/system/capabilities`).then((r) => r.json());
  assert.equal(typeof sysCaps.ffmpegAvailable, "boolean", "System capabilities must report ffmpegAvailable");
  assert.equal(sysCaps.ffmpegAvailable, true, "Expected ffmpegAvailable to be true for 1080p60 optimization");
  assert.equal(sysCaps.appVersion, expectedAppVersion, `Expected appVersion ${expectedAppVersion}, got ${sysCaps.appVersion}`);
  assert.equal(sysCaps.updaterSupported, false, `Expected updaterSupported false in web server mode, got ${sysCaps.updaterSupported}`);
  const updateCheck = await fetch(`${baseUrl}/api/system/update-check`).then((r) => r.json());
  assert.equal(updateCheck.currentVersion, expectedAppVersion, `Expected update-check currentVersion ${expectedAppVersion}, got ${updateCheck.currentVersion}`);
  assert.equal(updateCheck.available, false, `Expected update-check available false, got ${updateCheck.available}`);
  assert.equal(updateCheck.supported, false, `Expected update-check supported false, got ${updateCheck.supported}`);
  const debugLogRes = await fetch(`${baseUrl}/api/system/debug-log`);
  assert.equal(
    debugLogRes.status,
    200,
    `Expected GET /api/system/debug-log to return 200, got ${debugLogRes.status}`
  );
  const debugLog = await debugLogRes.json();
  assert.equal(
    typeof debugLog.log,
    "string",
    "Debug log endpoint must return a string log property"
  );
  console.log(`SYSTEM_CAPS_OK: ffmpegAvailable=${sysCaps.ffmpegAvailable}, appVersion=${sysCaps.appVersion}, updaterSupported=${sysCaps.updaterSupported}, debugLogBytes=${debugLog.log.length}`);

  const routes = await fetch(`${baseUrl}/api/routes`).then((r) => r.json());
  assert(
    routes.length >= 26,
    `Expected >= 26 starter HD video routes, got ${routes.length}`
  );
  const franceStarterCount = routes.filter((r) => r.country === "France").length;
  assert(
    franceStarterCount >= 16,
    `Expected >= 16 starter French HD video routes, got ${franceStarterCount}`
  );
  const nonVideo = routes.filter((r) => r.visualMode !== "video");
  assert.equal(
    nonVideo.length,
    0,
    `Expected 100% video routes in starter library, found non-video: ${nonVideo.map((r) => r.id).join(", ")}`
  );
  console.log(
    `STARTER_LIBRARY_OK: ${routes.length} real HD video routes ready (${franceStarterCount} in France)`
  );

  const landesRoute = routes.find((r) => r.name.includes("Landes de Gascogne"));
  assert(landesRoute, "Starter library must contain Landes de Gascogne");
  const valdromeStarter = routes.find((r) => r.name.includes("Valdrôme 1"));
  assert(valdromeStarter, "Starter library must contain Valdrôme 1");

  const uncachedDetail = await fetch(`${baseUrl}/api/routes/${landesRoute.id}`).then((r) => r.json());
  assert.equal(
    uncachedDetail.videoUrl,
    null,
    `Uncached route must have videoUrl === null, got ${uncachedDetail.videoUrl}`
  );
  assert.equal(
    uncachedDetail.videoCachedLocal,
    false,
    `Uncached route must have videoCachedLocal === false, got ${uncachedDetail.videoCachedLocal}`
  );

  const remoteStreamRes = await fetch(`${baseUrl}/media/remote-stream/${landesRoute.id}`);
  assert.equal(
    remoteStreamRes.status,
    404,
    `GET /media/remote-stream/${landesRoute.id} must return 404, got ${remoteStreamRes.status}`
  );
  const zipStreamRes = await fetch(`${baseUrl}/media/zip-stream/${landesRoute.id}`);
  assert.equal(
    zipStreamRes.status,
    404,
    `GET /media/zip-stream/${landesRoute.id} must return 404, got ${zipStreamRes.status}`
  );
  const directStartUncachedRes = await fetch(`${baseUrl}/api/ride/start`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ routeId: landesRoute.id, ghost: { mode: "none" } }),
  });
  assert.equal(
    directStartUncachedRes.status,
    400,
    `POST /api/ride/start on uncached video route must return 400, got ${directStartUncachedRes.status}`
  );
  console.log(
    `ZERO_STREAMING_API_OK: route=${landesRoute.id}, videoUrl=null, remoteStream=404, zipStream=404, startUncached=400`
  );

  const routesDir = path.join(dataDir, "routes");
  const landesDir = path.join(routesDir, landesRoute.id);
  const landesManifestPath = path.join(landesDir, "route.json");
  const landesManifest = JSON.parse(fs.readFileSync(landesManifestPath, "utf8"));
  landesManifest.videoUrl = mockSlowVideoUrl;
  landesManifest.videoFile = null;
  fs.writeFileSync(landesManifestPath, JSON.stringify(landesManifest, null, 2));
  fs.rmSync(path.join(landesDir, "zip_stream.json"), { force: true });

  const valdromeDir = path.join(routesDir, valdromeStarter.id);
  fs.copyFileSync(mockVideoPath, path.join(valdromeDir, "video_60fps.mp4"));
  const valdromeManifestPath = path.join(valdromeDir, "route.json");
  const valdromeManifest = JSON.parse(fs.readFileSync(valdromeManifestPath, "utf8"));
  valdromeManifest.videoFile = "video_60fps.mp4";
  fs.writeFileSync(valdromeManifestPath, JSON.stringify(valdromeManifest, null, 2));

  const valdromeDetailCheck = await fetch(`${baseUrl}/api/routes/${valdromeStarter.id}`).then((r) => r.json());
  assert.equal(valdromeDetailCheck.videoCachedLocal, true, "Pre-populated Valdrôme 1 must be cached local");
  assert.equal(valdromeDetailCheck.videoOptimized60fps, true, "Pre-populated Valdrôme 1 must report videoOptimized60fps");
  assert(
    valdromeDetailCheck.videoUrl &&
      valdromeDetailCheck.videoUrl.includes("/media/") &&
      valdromeDetailCheck.videoUrl.includes("video_60fps.mp4"),
    `Valdrôme 1 videoUrl must point to local /media/.../video_60fps.mp4, got ${valdromeDetailCheck.videoUrl}`
  );

  const executablePath = findHeadlessChrome();
  browser = await chromium.launch({
    headless: true,
    executablePath,
    args: [
      "--no-sandbox",
      "--disable-gpu-sandbox",
      "--autoplay-policy=no-user-gesture-required",
    ],
  });

  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
    locale: "fr-FR",
  });
  const page = await context.newPage();

  const consoleErrors = [];
  const pageErrors = [];
  const failedUrls = [];
  let expectedCancelledCacheUrl = null;
  let allowedCancelledConsoleErrors = 0;
  page.on("response", (res) => {
    if (res.status() >= 400) {
      if (expectedCancelledCacheUrl && res.url().includes(expectedCancelledCacheUrl)) {
        return;
      }
      failedUrls.push(`${res.status()} ${res.url()}`);
    }
  });
  page.on("console", (msg) => {
    if (msg.type() === "error") {
      if (
        expectedCancelledCacheUrl &&
        allowedCancelledConsoleErrors > 0 &&
        (msg.location()?.url?.includes(expectedCancelledCacheUrl) ||
          msg.text().includes("Failed to load resource"))
      ) {
        allowedCancelledConsoleErrors -= 1;
        return;
      }
      consoleErrors.push(msg.text());
    }
  });
  page.on("pageerror", (err) => {
    pageErrors.push(err.message);
  });

  await page.goto(baseUrl, { waitUntil: "networkidle" });
  await page.waitForSelector("li.route-card");
  await page.waitForTimeout(1000);

  const homeText = await page.textContent("body");
  assert(
    homeText && !homeText.includes("Vue rue"),
    "Home screen must not display any Vue rue / photo routes"
  );
  await page.screenshot({ path: path.join(screenshotDir, "01-home.png") });

  await page.getByRole("button", { name: /Réglages/i }).click();
  await page.waitForSelector("dialog[open]");
  const settingsText = await page.locator("dialog[open]").textContent();
  assert(
    settingsText && !settingsText.includes("Panoramax") && !settingsText.includes("Street View"),
    "Settings dialog must not contain Panoramax/Street View clutter"
  );
  assert(
    settingsText && settingsText.includes(`v${expectedAppVersion}`),
    `Settings dialog must display app version v${expectedAppVersion}, got: ${settingsText}`
  );
  await page.screenshot({ path: path.join(screenshotDir, "02-settings-dialog.png") });
  await page.locator("dialog[open]").getByLabel(/Prénom/i).fill("Papa");
  await page.locator("dialog[open]").getByLabel(/FTP/i).fill("220");
  await page.locator("dialog[open]").getByLabel(/Objectif hebdomadaire/i).fill("100");
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Enregistrer les réglages/i })
    .click();
  await page.waitForTimeout(250);
  const savedProfile = await fetch(`${baseUrl}/api/profile`).then((r) => r.json());
  assert.equal(savedProfile.riderName, "Papa", "Profile changes must persist");
  assert.equal(savedProfile.ftpWatts, 220, "FTP watts must persist");
  assert.equal(savedProfile.weeklyGoalKm, 100, "Weekly goal km must persist");

  await page.getByRole("button", { name: /Ouvrir les capteurs Bluetooth/i }).first().click();
  await page.waitForSelector("dialog[open]");
  await page.waitForTimeout(300);
  await page.locator("dialog[open]").getByRole("button", { name: /Tester la résistance/i }).click();
  await page.waitForTimeout(350);
  const sensorState = await fetch(`${baseUrl}/api/sensors`).then((r) => r.json());
  assert.equal(
    sensorState.lastTrainerCommand,
    "Sim +6.0 %",
    `Expected resistance test command Sim +6.0 %, got ${sensorState.lastTrainerCommand}`
  );
  await page.locator("dialog[open]").getByRole("button", { name: /Copier le log de diagnostic/i }).waitFor({ state: "visible" });
  assert.equal(
    await page.locator("dialog[open] .sensor-homy-pill").count(),
    0,
    "Flux Homy actif pill must stay hidden when remote debug is disabled"
  );
  await page.screenshot({ path: path.join(screenshotDir, "16-sensor-dialog.png") });
  await page.keyboard.press("Escape");
  await page.waitForTimeout(200);
  console.log(`SENSOR_DIAGNOSTICS_OK: cmd=${sensorState.lastTrainerCommand}, livePower=${sensorState.livePowerW}W`);

  await page.getByRole("button", { name: /Réglages/i }).click();
  await page.waitForSelector("dialog[open]");
  await page.locator("dialog[open]").getByLabel(/Envoyer le flux de debug vers Homy/i).check();
  await page.locator("dialog[open]").getByLabel(/URL du collecteur Homy/i).fill(homyIngestUrl);
  const tokenInput = page.locator("dialog[open]").getByLabel(/Clé d'accès/i);
  await tokenInput.fill("e2e-homy-token");
  assert.equal(await tokenInput.getAttribute("type"), "password", "Homy token input must be masked by default");
  await page.locator("dialog[open]").getByRole("button", { name: /^Afficher$/i }).click();
  assert.equal(await tokenInput.getAttribute("type"), "text", "Afficher button must reveal Homy token");
  await page.locator("dialog[open]").getByRole("button", { name: /^Masquer$/i }).click();
  assert.equal(await tokenInput.getAttribute("type"), "password", "Masquer button must re-mask Homy token");
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Enregistrer les réglages/i })
    .click();
  await page.waitForTimeout(250);
  const homyProfile = await fetch(`${baseUrl}/api/profile`).then((r) => r.json());
  assert.equal(homyProfile.remoteDebugEnabled, true, "remoteDebugEnabled must persist as true");
  assert.equal(homyProfile.remoteDebugUrl, homyIngestUrl, "remoteDebugUrl must persist");
  assert.equal(homyProfile.remoteDebugToken, "e2e-homy-token", "remoteDebugToken must persist");

  await page.getByRole("button", { name: /Ouvrir les capteurs Bluetooth/i }).first().click();
  await page.waitForSelector("dialog[open]");
  await page.locator("dialog[open] .sensor-homy-pill", { hasText: "Flux Homy actif" }).waitFor({ state: "visible" });
  await page.locator("dialog[open]").getByRole("button", { name: /Tester la résistance/i }).click();
  const homyDeadline = Date.now() + 12000;
  while (homyReceived.length === 0 && Date.now() < homyDeadline) {
    await page.waitForTimeout(300);
  }
  assert(
    homyReceived.length > 0,
    `Expected mock Homy ingest server at ${homyIngestUrl} to receive a batched telemetry POST`
  );
  assert.equal(
    homyReceived[0].auth,
    "Bearer e2e-homy-token",
    "Mock Homy ingest POST must carry Bearer e2e-homy-token"
  );
  assert(
    homyReceived[0].body && typeof homyReceived[0].body === "object",
    `Expected JSON payload on mock Homy ingest POST, got: ${homyReceived[0].raw}`
  );
  await page.keyboard.press("Escape");
  await page.waitForTimeout(200);

  await page.getByRole("button", { name: /Réglages/i }).click();
  await page.waitForSelector("dialog[open]");
  await page.locator("dialog[open]").getByLabel(/Envoyer le flux de debug vers Homy/i).uncheck();
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Enregistrer les réglages/i })
    .click();
  await page.waitForTimeout(250);
  const disabledHomyProfile = await fetch(`${baseUrl}/api/profile`).then((r) => r.json());
  assert.equal(disabledHomyProfile.remoteDebugEnabled, false, "remoteDebugEnabled must persist as false after disabling");
  console.log(`HOMY_REMOTE_DEBUG_OK: batches=${homyReceived.length}, firstBytes=${homyReceived[0].raw.length}`);

  await page.getByRole("button", { name: /Ajouter des parcours/i }).click();
  await page.waitForSelector("dialog[open]");
  await page.waitForTimeout(1200);
  const catalogCount = await page.locator("dialog[open] li.catalog-row").count();
  assert(
    catalogCount >= 110,
    `Expected >= 110 real video routes in catalog, got ${catalogCount}`
  );

  const catalogFilterButtonsText = await page
    .locator("dialog[open] .catalog-filter-bar button")
    .allTextContents();
  const catalogBadgesText = await page
    .locator("dialog[open] .codec-badge")
    .allTextContents();
  const visibleCatalogPanelText =
    (await page.locator("dialog[open] [role='tabpanel']:not([hidden])").textContent()) || "";
  for (const forbidden of ["Streaming HD", "Téléchargement local", "YouTube"]) {
    assert(
      !catalogFilterButtonsText.some((txt) => txt.includes(forbidden)),
      `Catalog filter bar must not contain '${forbidden}': ${catalogFilterButtonsText.join(", ")}`
    );
    assert(
      !catalogBadgesText.some((txt) => txt.includes(forbidden)),
      `Catalog badges must not contain '${forbidden}'`
    );
    assert(
      !visibleCatalogPanelText.includes(forbidden),
      `Catalog tabpanel must not contain '${forbidden}'`
    );
  }

  await page.locator("dialog[open] .catalog-filter-bar").getByRole("button", { name: /^Montagne\b/i }).click();
  await page.waitForTimeout(150);
  const montagneCount = await page.locator("dialog[open] li.catalog-row").count();
  assert(montagneCount > 0, `Expected > 0 routes for Montagne filter, got ${montagneCount}`);

  await page.locator("dialog[open] .catalog-filter-bar").getByRole("button", { name: /^Vallonné/i }).click();
  await page.waitForTimeout(150);
  const vallonneCount = await page.locator("dialog[open] li.catalog-row").count();
  assert(vallonneCount > 0, `Expected > 0 routes for Vallonné filter, got ${vallonneCount}`);

  await page.locator("dialog[open] .catalog-filter-bar").getByRole("button", { name: /^Plat\b/i }).click();
  await page.waitForTimeout(150);
  const platCount = await page.locator("dialog[open] li.catalog-row").count();
  assert(platCount > 0, `Expected > 0 routes for Plat filter, got ${platCount}`);

  await page.locator("dialog[open] .catalog-filter-bar").getByRole("button", { name: /^France\b/i }).click();
  await page.waitForTimeout(200);
  const franceCatalogCount = await page.locator("dialog[open] li.catalog-row").count();
  assert(
    franceCatalogCount >= 98,
    `Expected >= 98 French video routes in catalog, got ${franceCatalogCount}`
  );
  await page.screenshot({ path: path.join(screenshotDir, "03-catalog-dialog.png") });
  await page.locator("dialog[open]").getByRole("button", { name: /^Pyrénées\b/i }).click();
  await page.waitForTimeout(200);
  const pyreneesCount = await page.locator("dialog[open] li.catalog-row").count();
  assert(
    pyreneesCount >= 10,
    `Expected >= 10 Pyrenean routes on massif filter, got ${pyreneesCount}`
  );
  await page.locator("dialog[open]").getByRole("button", { name: /^Provence & Verdon\b/i }).click();
  await page.waitForTimeout(200);
  const provenceCount = await page.locator("dialog[open] li.catalog-row").count();
  assert(
    provenceCount >= 10,
    `Expected >= 10 Provence & Verdon routes on massif filter, got ${provenceCount}`
  );
  await page.locator("dialog[open]").getByRole("button", { name: /^Tous massifs\b/i }).click();
  await page.waitForTimeout(150);
  const searchInput = page.locator("dialog[open] input[type='search']");
  await searchInput.fill("Ventoux");
  await page.waitForTimeout(200);
  const ventouxCount = await page.locator("dialog[open] li.catalog-row").count();
  assert(
    ventouxCount >= 5,
    `Expected >= 5 Mont Ventoux routes on search, got ${ventouxCount}`
  );
  await searchInput.fill("");
  await page.waitForTimeout(150);

  await page.locator("dialog[open]").getByRole("tab", { name: /Séances \(\.zwo\)/i }).click();
  await page.waitForTimeout(200);
  const zwoXml = `<workout_file><name>Prépa Ventoux</name><description>Test ZWO</description><category>Montagne</category><workout><Warmup Duration="300" PowerLow="0.50" PowerHigh="0.70"/><SteadyState Duration="600" Power="0.85" Cadence="80"/><Cooldown Duration="300" PowerLow="0.65" PowerHigh="0.45"/></workout></workout_file>`;
  const zwoRes = await fetch(`${baseUrl}/api/workouts/import-zwo`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ filename: "prepa-ventoux.zwo", zwoContent: zwoXml }),
  });
  assert.equal(zwoRes.status, 200, "ZWO workout import must return 200");
  const allWorkouts = await fetch(`${baseUrl}/api/workouts`).then((r) => r.json());
  assert(
    allWorkouts.some((w) => w.name === "Prépa Ventoux"),
    "Imported ZWO workout must appear in /api/workouts"
  );
  await page.locator("dialog[open]").getByRole("tab", { name: /Ajouter une vidéo/i }).click();
  await page.waitForTimeout(200);
  await page.keyboard.press("Escape");
  await page.waitForTimeout(200);
  console.log(
    `CATALOG_OK: ${catalogCount} total local-only routes (France=${franceCatalogCount}, Pyrénées=${pyreneesCount}, Provence=${provenceCount}, Ventoux=${ventouxCount}, Montagne=${montagneCount}, Vallonné=${vallonneCount}, Plat=${platCount}, workouts=${allWorkouts.length})`
  );

  await page
    .locator("li.route-card", { hasText: "Menglonnais" })
    .locator("button.fav-btn")
    .click();
  await page.waitForTimeout(200);
  await page.getByRole("button", { name: /^Favoris/i }).click();
  await page.waitForTimeout(200);
  assert.equal(await page.locator("li.route-card").count(), 1, "Favoris filter should show 1 route");
  await page
    .locator("li.route-card", { hasText: "Menglonnais" })
    .locator("button.fav-btn")
    .click();
  await page.getByRole("button", { name: /^Tous/i }).click();
  await page.waitForTimeout(200);

  const bgPreloadPromise = fetch(`${baseUrl}/api/routes/${landesRoute.id}/cache-video`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({}),
  }).catch(() => null);
  await page.locator(".preload-banner").waitFor({ state: "visible", timeout: 10000 });
  const preloadBannerText = (await page.locator(".preload-banner").textContent()) || "";
  assert(
    preloadBannerText.includes("Préparation locale") && preloadBannerText.includes("Landes de Gascogne"),
    `Expected Home preload banner to display active route, got: ${preloadBannerText}`
  );
  await page
    .locator("li.route-card", { hasText: "Landes de Gascogne" })
    .locator(".tag-chip--preparing")
    .waitFor({ state: "visible", timeout: 10000 });
  await page
    .locator("li.route-card", { hasText: "Landes de Gascogne" })
    .locator(".route-card-body")
    .click();
  await page.waitForSelector("dialog[open]");
  const bgStartBtn = page
    .locator("dialog[open]")
    .getByRole("button", { name: /Démarrer la sortie/i });
  assert(
    await bgStartBtn.isEnabled(),
    "Start ride button must remain enabled when route is already preparing in background"
  );
  await page.keyboard.press("Escape");
  await page.waitForTimeout(150);
  await fetch(`${baseUrl}/api/routes/${landesRoute.id}/cancel-video`, { method: "POST" });
  await bgPreloadPromise;
  await page.locator(".preload-banner").waitFor({ state: "hidden", timeout: 10000 });
  console.log(`HOME_PRELOAD_BANNER_OK: "${preloadBannerText.trim()}"`);

  await page
    .locator("li.route-card", { hasText: "Landes de Gascogne" })
    .locator(".route-card-body")
    .click();
  await page.waitForSelector("dialog[open]");
  assert.equal(
    await page.locator("dialog[open]").getByRole("button", { name: /Télécharger en local/i }).count(),
    0,
    "StartRideDialog must not expose a manual Télécharger en local button"
  );
  assert.equal(
    await page.locator("dialog[open]").getByRole("button", { name: /Optimiser en 1080p/i }).count(),
    0,
    "StartRideDialog must not expose a manual Optimiser en 1080p button"
  );
  const startDialogStatusText = (await page.locator("dialog[open]").textContent()) || "";
  assert(
    startDialogStatusText.includes("préparée automatiquement au premier départ"),
    `StartRideDialog must explain automatic local preparation, got: ${startDialogStatusText}`
  );
  await page.screenshot({ path: path.join(screenshotDir, "04-start-ride-dialog.png") });
  await page.locator("dialog[open]").getByRole("button", { name: /Lièvre/i }).click();

  expectedCancelledCacheUrl = `/api/routes/${landesRoute.id}/cache-video`;
  allowedCancelledConsoleErrors = 1;
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Démarrer la sortie/i })
    .click();

  const startDialogProgress = page.locator("dialog[open] progress");
  const cancelDownloadBtn = page
    .locator("dialog[open]")
    .getByRole("button", { name: /Annuler le téléchargement/i });
  await startDialogProgress.waitFor({ state: "visible", timeout: 10000 });
  await cancelDownloadBtn.waitFor({ state: "visible", timeout: 10000 });

  const slowRequestDeadline = Date.now() + 5000;
  while (mockSlowVideoDownloads === 0 && Date.now() < slowRequestDeadline) {
    await page.waitForTimeout(50);
  }
  assert(
    mockSlowVideoDownloads > 0,
    "Throttled /slow-ride.mp4 endpoint must have received the download request before cancel"
  );

  await page.keyboard.press("Escape");
  await page.waitForTimeout(150);
  assert(
    await page.locator("dialog[open]").isVisible(),
    "Escape must not dismiss StartRideDialog during active video download"
  );

  await cancelDownloadBtn.click();
  const retryStartBtn = page
    .locator("dialog[open]")
    .getByRole("button", { name: /Démarrer la sortie/i });
  await retryStartBtn.waitFor({ state: "visible", timeout: 10000 });
  await startDialogProgress.waitFor({ state: "hidden", timeout: 10000 });
  await page.waitForTimeout(300);
  assert.equal(
    await page.locator("dialog[open] [role='alert']").count(),
    0,
    "Cancelling video preparation must leave StartRideDialog clean with no error alert"
  );
  assert(
    await retryStartBtn.isEnabled(),
    "Start ride button must be re-enabled immediately after cancelling download"
  );

  landesManifest.videoUrl = mockVideoUrl;
  landesManifest.videoFile = null;
  fs.writeFileSync(landesManifestPath, JSON.stringify(landesManifest, null, 2));

  const mockDownloadsBeforeAuto = mockVideoDownloads;
  await retryStartBtn.click();

  await page.waitForFunction(
    () => {
      const v = document.querySelector("video");
      return Boolean(v && v.readyState >= 3 && v.videoWidth >= 640 && v.currentTime > 0.25);
    },
    null,
    { timeout: 120000 }
  );
  expectedCancelledCacheUrl = null;
  allowedCancelledConsoleErrors = 0;

  assert(
    mockVideoDownloads > mockDownloadsBeforeAuto,
    "Auto-download retry must have fetched MP4 from local mock HTTP server"
  );
  console.log(
    `CANCEL_AND_RETRY_OK [Landes de Gascogne]: slowDownloads=${mockSlowVideoDownloads}, retryDownloads=${mockVideoDownloads - mockDownloadsBeforeAuto}`
  );
  const landesVideoMeta = await page.evaluate(() => {
    const v = document.querySelector("video");
    return {
      src: v ? v.currentSrc || v.getAttribute("src") || "" : "",
      ytCount: document.querySelectorAll("[data-player-type='youtube']").length,
      iframeCount: document.querySelectorAll("iframe").length,
    };
  });
  assert(
    landesVideoMeta.src.includes("/media/") && landesVideoMeta.src.includes("video_60fps.mp4"),
    `Landes de Gascogne must play local /media/.../video_60fps.mp4, got: ${landesVideoMeta.src}`
  );
  assert.equal(landesVideoMeta.ytCount, 0, "Zero YouTube players allowed");
  assert.equal(landesVideoMeta.iframeCount, 0, "Zero iframe elements allowed");

  const frameA = await page.screenshot({ clip: { x: 320, y: 240, width: 640, height: 320 } });
  let prevTime = -1;
  let freezes = 0;
  let jumps = 0;
  let maxDrift = 0;
  let lastRate = 0;
  let videoRes = "";

  for (let i = 0; i < 10; i++) {
    await page.waitForTimeout(500);
    const snap = await page.evaluate(async () => {
      const t = await fetch("/api/ride/telemetry").then((r) => r.json());
      const v = document.querySelector("video");
      return {
        vTarget: t.videoTargetSec,
        vTime: v ? v.currentTime : 0,
        vRate: v ? v.playbackRate : 0,
        w: v ? v.videoWidth : 0,
        h: v ? v.videoHeight : 0,
      };
    });
    if (prevTime >= 0) {
      const dt = snap.vTime - prevTime;
      if (dt <= 0.001) freezes++;
      if (Math.abs(dt) > 1.8) jumps++;
    }
    prevTime = snap.vTime;
    if (snap.vTarget !== null) {
      maxDrift = Math.max(maxDrift, Math.abs(snap.vTime - snap.vTarget));
    }
    lastRate = snap.vRate;
    videoRes = `${snap.w}x${snap.h}`;
  }

  const frameB = await page.screenshot({ clip: { x: 320, y: 240, width: 640, height: 320 } });
  assert(!frameA.equals(frameB), "Landes de Gascogne: video frames must visually advance");
  assert.equal(freezes, 0, `Landes de Gascogne: expected 0 freezes, got ${freezes}`);
  assert.equal(jumps, 0, `Landes de Gascogne: expected 0 jumps, got ${jumps}`);
  assert(maxDrift < 2.5, `Landes de Gascogne: expected maxDrift < 2.5s, got ${maxDrift.toFixed(2)}s`);

  await page.waitForFunction(
    () => {
      const tiles = Array.from(document.querySelectorAll("img.minimap-tile"));
      return tiles.length > 0 && tiles.some((img) => img.complete && img.naturalWidth > 0);
    },
    null,
    { timeout: 10000 }
  );
  const mapPolyCount = await page.locator(".minimap-overlay polyline").count();
  assert(mapPolyCount >= 1, "Maps minimap must render GPS route polyline");
  assert.equal(
    await page.locator(".elevation-zoom-btn").count(),
    0,
    "Live ride HUD must not expose .elevation-zoom-btn"
  );
  assert.equal(
    await page.locator(".minimap-controls").count(),
    0,
    "Live ride HUD must not expose .minimap-controls"
  );

  await page.getByRole("button", { name: /^Ouvrir$/i }).click();
  await page.waitForTimeout(100);
  await page.getByRole("button", { name: /Sprint 360 W/i }).click();
  await page.waitForTimeout(3000);
  const sprintRate = await page.evaluate(() => {
    const v = document.querySelector("video");
    return v ? v.playbackRate : 0;
  });
  assert(
    sprintRate > lastRate,
    `Landes de Gascogne: Sprint 360 W must raise playbackRate (${lastRate.toFixed(2)} -> ${sprintRate.toFixed(2)})`
  );
  await page.getByRole("button", { name: /^Réduire$/i }).click();
  await page.waitForTimeout(150);

  await page.screenshot({ path: path.join(screenshotDir, "05-ride-video-cockpit.png") });
  console.log(
    `FLOW1_AUTO_DOWNLOAD_OK [Landes de Gascogne]: ${videoRes}, src=${landesVideoMeta.src}, freezes=${freezes}, jumps=${jumps}, maxDrift=${maxDrift.toFixed(2)}s`
  );

  await page.keyboard.press("Space");
  await page.waitForTimeout(350);
  assert(
    await page.evaluate(() => Boolean(document.querySelector("video")?.paused)),
    "Space must pause video"
  );
  await page.screenshot({ path: path.join(screenshotDir, "06-ride-paused.png") });
  await page.getByRole("button", { name: /^Reprendre$/i }).click();
  await page.waitForTimeout(600);

  await page.mouse.move(640, 400);
  await page.waitForTimeout(200);
  await page.getByRole("button", { name: /Terminer/i }).first().click();
  await page.waitForSelector("dialog[open]");
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Terminer la sortie/i })
    .click();
  await page.waitForSelector("text=Retour aux parcours", { timeout: 10000 });
  await page.waitForTimeout(400);
  await page.screenshot({ path: path.join(screenshotDir, "07-summary.png") });
  await page.getByRole("button", { name: /Retour aux parcours/i }).click();
  await page.waitForSelector("li.route-card");
  await page.waitForTimeout(300);

  const landesCardText =
    (await page.locator("li.route-card", { hasText: "Landes de Gascogne" }).textContent()) || "";
  assert(
    landesCardText.includes("Local HD"),
    `Landes de Gascogne card must show 'Local HD' badge after auto-download, got: ${landesCardText}`
  );
  const landesAfterDetail = await fetch(`${baseUrl}/api/routes/${landesRoute.id}`).then((r) => r.json());
  assert.equal(landesAfterDetail.videoCachedLocal, true, "Landes de Gascogne must report videoCachedLocal === true");
  assert.equal(landesAfterDetail.videoOptimized60fps, true, "Landes de Gascogne must report videoOptimized60fps === true");
  assert(
    landesAfterDetail.videoUrl &&
      landesAfterDetail.videoUrl.includes("/media/") &&
      landesAfterDetail.videoUrl.includes("video_60fps.mp4"),
    `Landes de Gascogne videoUrl must now be /media/.../video_60fps.mp4, got: ${landesAfterDetail.videoUrl}`
  );

  await page
    .locator("li.route-card", { hasText: "Landes de Gascogne" })
    .locator(".route-card-body")
    .click();
  await page.waitForSelector("dialog[open]");
  const pbBtn = page.locator("dialog[open]").getByRole("button", { name: /Mon record/i });
  assert(await pbBtn.isDisabled(), "Mon record ghost should remain locked after partial ride");
  const landesReadyDialogText = (await page.locator("dialog[open]").textContent()) || "";
  assert(
    landesReadyDialogText.includes("Vidéo locale prête · HD"),
    `Expected ready HD badge in StartRideDialog, got: ${landesReadyDialogText}`
  );
  await page.keyboard.press("Escape");
  await page.waitForTimeout(200);

  await page
    .locator("li.route-card", { hasText: "Valdrôme 1" })
    .locator(".route-card-body")
    .click();
  await page.waitForSelector("dialog[open]");
  const valdromeDialogText = (await page.locator("dialog[open]").textContent()) || "";
  assert(
    valdromeDialogText.includes("Vidéo locale prête · HD"),
    `Expected Valdrôme 1 to show local HD ready status, got: ${valdromeDialogText}`
  );
  const startSlider = page.locator("dialog[open] input[type='range']").first();
  await startSlider.fill("3000");
  await page.waitForTimeout(150);
  await page.locator("dialog[open]").getByRole("button", { name: /Séance guidée/i }).click();
  await page.waitForTimeout(200);
  await page.locator("dialog[open]").getByRole("button", { name: /Seuil & Côtes/i }).click();
  await page.waitForTimeout(200);
  await page.screenshot({ path: path.join(screenshotDir, "12-start-erg-dialog.png") });
  await page.locator("dialog[open]").getByRole("button", { name: /Démarrer la sortie/i }).click();

  await page.waitForFunction(
    () => {
      const v = document.querySelector("video");
      return Boolean(v && v.readyState >= 3 && v.videoWidth >= 640);
    },
    null,
    { timeout: 15000 }
  );
  const valdromeVideoMeta = await page.evaluate(() => {
    const v = document.querySelector("video");
    return {
      src: v ? v.currentSrc || v.getAttribute("src") || "" : "",
      ytCount: document.querySelectorAll("[data-player-type='youtube']").length,
      iframeCount: document.querySelectorAll("iframe").length,
    };
  });
  assert(
    valdromeVideoMeta.src.includes("/media/") && valdromeVideoMeta.src.includes("video_60fps.mp4"),
    `Valdrôme 1 must play local /media/.../video_60fps.mp4, got: ${valdromeVideoMeta.src}`
  );
  assert.equal(valdromeVideoMeta.ytCount, 0, "Zero YouTube players allowed on Valdrôme 1");
  assert.equal(valdromeVideoMeta.iframeCount, 0, "Zero iframes allowed on Valdrôme 1");
  await page.waitForTimeout(1500);

  const ergTelBefore = await fetch(`${baseUrl}/api/ride/telemetry`).then((r) => r.json());
  assert(ergTelBefore.distanceM >= 2950, `Expected start-at-km >= 2950m, got ${ergTelBefore.distanceM}`);
  assert(ergTelBefore.workout && ergTelBefore.workout.workoutId === "seuil-3x8", "Expected active ERG workout");
  assert(ergTelBefore.wattsPerKg > 0, "Expected live wattsPerKg");

  await page.getByRole("button", { name: /Augmenter la cible ERG/i }).click();
  await page.waitForTimeout(250);
  await page.keyboard.press("ArrowUp");
  await page.waitForTimeout(250);
  await page.getByRole("button", { name: /Bloc suivant/i }).click();
  await page.waitForTimeout(300);
  assert.equal(
    await page.locator(".elevation-zoom-btn").count(),
    0,
    "ERG ride HUD must not expose .elevation-zoom-btn"
  );
  assert.equal(
    await page.locator(".minimap-controls").count(),
    0,
    "ERG ride HUD must not expose .minimap-controls"
  );
  const ergTelAfter = await fetch(`${baseUrl}/api/ride/telemetry`).then((r) => r.json());
  assert.equal(ergTelAfter.workout.biasPct, 110, "Expected ERG bias +5% then ArrowUp to reach 110%");
  assert.equal(ergTelAfter.workout.blockIndex, 1, "Expected skip block to advance to block 1");
  await page.screenshot({ path: path.join(screenshotDir, "13-ride-erg-cockpit.png") });
  console.log(
    `ERG_AND_START_KM_OK: start=${(ergTelBefore.distanceM / 1000).toFixed(2)}km, block=${ergTelAfter.workout.blockLabel}, target=${ergTelAfter.workout.targetWatts}W, bias=${ergTelAfter.workout.biasPct}%`
  );

  await page.mouse.move(640, 400);
  await page.waitForTimeout(200);
  await page.getByRole("button", { name: /Terminer/i }).first().click();
  await page.waitForSelector("dialog[open]");
  await page.locator("dialog[open]").getByRole("button", { name: /Terminer la sortie/i }).click();
  await page.waitForSelector("text=Retour aux parcours", { timeout: 10000 });
  await page.waitForTimeout(400);
  await page.screenshot({ path: path.join(screenshotDir, "14-summary-zones-export.png") });

  const historyList = await fetch(`${baseUrl}/api/history`).then((r) => r.json());
  assert(historyList.length >= 2, `Expected >= 2 rides in history, got ${historyList.length}`);
  const latestRide = historyList[0];
  const gpxText = await fetch(`${baseUrl}/api/history/${latestRide.id}/export?format=gpx`).then((r) => {
    assert.equal(r.status, 200, "GPX export must return 200");
    return r.text();
  });
  assert(gpxText.includes("<gpx") && gpxText.includes("<trkpt"), "GPX export must contain valid trackpoints");
  const tcxText = await fetch(`${baseUrl}/api/history/${latestRide.id}/export?format=tcx`).then((r) => {
    assert.equal(r.status, 200, "TCX export must return 200");
    return r.text();
  });
  assert(
    tcxText.includes("<TrainingCenterDatabase") && tcxText.includes("<Trackpoint"),
    "TCX export must contain valid TrainingCenterDatabase"
  );
  console.log(`EXPORT_OK: GPX=${gpxText.length}B, TCX=${tcxText.length}B`);

  await page.getByRole("button", { name: /Retour aux parcours/i }).click();
  await page.waitForSelector("li.route-card");
  await page.waitForTimeout(300);
  const updatedRoutes = await fetch(`${baseUrl}/api/routes`).then((r) => r.json());
  const valdromeRoute = updatedRoutes.find((r) => r.name.includes("Valdrôme 1"));
  assert(
    valdromeRoute && valdromeRoute.resumeDistanceM >= 2950,
    `Expected resume checkpoint >= 2950m on Valdrôme 1, got ${valdromeRoute?.resumeDistanceM}`
  );
  await page.getByRole("button", { name: /^Historique/i }).click();
  await page.waitForTimeout(300);
  await page.screenshot({ path: path.join(screenshotDir, "15-history-dashboard.png") });
  const beforeDeleteCount = (await fetch(`${baseUrl}/api/history`).then((r) => r.json())).length;
  await page.locator(".history-delete-btn").first().click();
  await page.waitForTimeout(150);
  await page.getByRole("button", { name: /Supprimer \?/i }).first().click();
  await page.waitForTimeout(300);
  const afterDeleteCount = (await fetch(`${baseUrl}/api/history`).then((r) => r.json())).length;
  assert.equal(
    afterDeleteCount,
    beforeDeleteCount - 1,
    `Expected history count to decrement (${beforeDeleteCount} -> ${afterDeleteCount})`
  );
  console.log(`CHECKPOINT_AND_DASHBOARD_OK: resume=${(valdromeRoute.resumeDistanceM / 1000).toFixed(2)}km, history=${beforeDeleteCount}->${afterDeleteCount}`);

  await page.getByRole("button", { name: /^Tous/i }).click();
  await page.waitForSelector("li.route-card");
  await fetch(`${baseUrl}/api/simulator/input`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ powerW: 240, cadenceRpm: 88, heartRateBpm: 145 }),
  });
  const mockDownloadsBeforeRepeat = mockVideoDownloads;
  const repeatStartMs = Date.now();
  await page
    .locator("li.route-card", { hasText: "Landes de Gascogne" })
    .locator(".route-card-body")
    .click();
  await page.waitForSelector("dialog[open]");
  const resetStartBtnFlow3 = page.locator("dialog[open]").getByRole("button", { name: /Depuis le départ/i });
  if (await resetStartBtnFlow3.count()) {
    await resetStartBtnFlow3.click();
    await page.waitForTimeout(100);
  }
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Démarrer la sortie/i })
    .click();
  await page.waitForSelector(".hud-primary-speed", { timeout: 10000 });
  await page.waitForFunction(
    () => {
      const v = document.querySelector("video");
      return Boolean(v && v.readyState >= 3 && v.videoWidth >= 640);
    },
    null,
    { timeout: 10000 }
  );
  const repeatElapsedMs = Date.now() - repeatStartMs;
  assert.equal(
    mockVideoDownloads,
    mockDownloadsBeforeRepeat,
    "Subsequent ride on Landes de Gascogne must NOT re-download video"
  );
  assert(
    repeatElapsedMs < 10000,
    `Subsequent ride on already-local Landes de Gascogne must start instantly, took ${repeatElapsedMs}ms`
  );
  assert.equal(
    await page.locator(".elevation-zoom-btn").count(),
    0,
    "Auto-pause ride HUD must not expose .elevation-zoom-btn"
  );
  assert.equal(
    await page.locator(".minimap-controls").count(),
    0,
    "Auto-pause ride HUD must not expose .minimap-controls"
  );
  await fetch(`${baseUrl}/api/simulator/input`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ powerW: 240, cadenceRpm: 88, heartRateBpm: 145 }),
  });
  await page.waitForTimeout(1500);

  await fetch(`${baseUrl}/api/simulator/input`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ powerW: 0, cadenceRpm: 0, heartRateBpm: 112 }),
  });
  const autoPauseBanner = page.locator(".autopause-banner");
  await autoPauseBanner.waitFor({ state: "visible", timeout: 10000 });
  await page.waitForTimeout(2200);
  const pauseBannerText = await autoPauseBanner.textContent();
  assert(
    pauseBannerText && pauseBannerText.includes("Pause automatique ("),
    `Expected live timer in auto-pause banner, got: ${pauseBannerText}`
  );

  await fetch(`${baseUrl}/api/simulator/input`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ powerW: 240, cadenceRpm: 88, heartRateBpm: 145 }),
  });
  await autoPauseBanner.waitFor({ state: "hidden", timeout: 5000 });
  await page.waitForTimeout(1200);

  await fetch(`${baseUrl}/api/simulator/input`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ powerW: 0, cadenceRpm: 0, heartRateBpm: 112 }),
  });
  await autoPauseBanner.waitFor({ state: "visible", timeout: 10000 });
  await page.waitForTimeout(2000);

  await page.mouse.move(640, 400);
  await page.waitForTimeout(200);
  await page.getByRole("button", { name: /Terminer/i }).first().click();
  await page.waitForSelector("dialog[open]");
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Terminer la sortie/i })
    .click();
  await page.waitForSelector("text=Retour aux parcours", { timeout: 10000 });
  await page.waitForTimeout(400);
  await page.screenshot({ path: path.join(screenshotDir, "17-summary-autopause.png") });

  const autoPauseSummaryText = await page.locator(".summary-card").textContent();
  assert(
    autoPauseSummaryText &&
      autoPauseSummaryText.includes("1 pause") &&
      autoPauseSummaryText.includes("Total"),
    `Expected pause summary text with '1 pause' and 'Total', got: ${autoPauseSummaryText}`
  );
  const postPauseHistory = await fetch(`${baseUrl}/api/history`).then((r) => r.json());
  const pauseRide = postPauseHistory[0];
  assert.equal(
    pauseRide.pauseCount,
    1,
    `Expected exactly 1 counted mid-ride pause (ignoring trailing pause), got ${pauseRide.pauseCount}`
  );
  assert(
    pauseRide.pausedSec >= 1.0 && pauseRide.pausedSec < 4.5,
    `Expected pausedSec in [1.0, 4.5), got ${pauseRide.pausedSec}`
  );
  console.log(
    `AUTOPAUSE_SUMMARY_OK: instantStartMs=${repeatElapsedMs}, pauseCount=${pauseRide.pauseCount}, pausedSec=${pauseRide.pausedSec.toFixed(2)}s, durationSec=${pauseRide.durationSec.toFixed(2)}s`
  );

  await page.goto(baseUrl, { waitUntil: "networkidle" });
  await page.waitForSelector("li.route-card");
  await fetch(`${baseUrl}/api/simulator/input`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ powerW: 0, cadenceRpm: 0, heartRateBpm: 95 }),
  });
  await page.waitForTimeout(250);

  await page
    .locator("li.route-card", { hasText: "Landes de Gascogne" })
    .locator(".route-card-body")
    .click();
  await page.waitForSelector("dialog[open]");
  const resetStartBtnFlow4 = page.locator("dialog[open]").getByRole("button", { name: /Depuis le départ/i });
  if (await resetStartBtnFlow4.count()) {
    await resetStartBtnFlow4.click();
    await page.waitForTimeout(100);
  }
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Démarrer la sortie/i })
    .click();
  await page.waitForSelector(".hud-primary-speed", { timeout: 15000 });
  await page.waitForSelector("video", { timeout: 15000 });
  assert.equal(
    mockVideoDownloads,
    mockDownloadsBeforeRepeat,
    "Zero-speed ride on local Landes de Gascogne must not re-download video"
  );
  assert.equal(
    await page.locator("[data-player-type='youtube']").count(),
    0,
    "Zero YouTube players allowed in Flow 4"
  );
  assert.equal(
    await page.locator("iframe").count(),
    0,
    "Zero iframes allowed in Flow 4"
  );
  await page.waitForTimeout(2500);

  const stationaryTel = await fetch(`${baseUrl}/api/ride/telemetry`).then((r) => r.json());
  assert.equal(
    stationaryTel.speedKmh,
    0,
    `Landes de Gascogne: speedKmh must stay 0 without pedaling, got ${stationaryTel.speedKmh}`
  );
  assert.equal(
    stationaryTel.distanceM,
    0,
    `Landes de Gascogne: distanceM must stay 0 without pedaling, got ${stationaryTel.distanceM}`
  );

  const mp4Snap = await page.evaluate(() => {
    const v = document.querySelector("video");
    return {
      exists: Boolean(v),
      paused: v ? v.paused : false,
      currentTime: v ? v.currentTime : -1,
      src: v ? v.currentSrc || v.getAttribute("src") || "" : "",
    };
  });
  assert(mp4Snap.exists, "Landes de Gascogne: local MP4 video element must exist");
  assert(
    mp4Snap.src.includes("/media/") && mp4Snap.src.includes("video_60fps.mp4"),
    `Landes de Gascogne Flow 4 must play local MP4, got: ${mp4Snap.src}`
  );
  assert.equal(
    mp4Snap.paused,
    true,
    "Landes de Gascogne: MP4 video must remain paused at 0 km/h"
  );
  assert(
    mp4Snap.currentTime < 0.5,
    `Landes de Gascogne: MP4 currentTime must stay < 0.5s at 0 km/h, got ${mp4Snap.currentTime}`
  );

  await fetch(`${baseUrl}/api/simulator/input`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ powerW: 280, cadenceRpm: 88, heartRateBpm: 145 }),
  });

  await page.waitForFunction(
    () => {
      const v = document.querySelector("video");
      return Boolean(v && !v.paused && v.currentTime > 0.25);
    },
    null,
    { timeout: 15000 }
  );

  console.log("ZERO_SPEED_STATIONARY_OK [Landes de Gascogne] (local-mp4)");
  await fetch(`${baseUrl}/api/ride/finish`, { method: "POST" });

  assert.equal(pageErrors.length, 0, `Page errors: ${pageErrors.join("; ")}`);
  const realConsoleErrors = consoleErrors.filter(
    (e) =>
      !e.includes("fonts.googleapis.com") &&
      !e.includes("fonts.gstatic.com")
  );
  assert.equal(
    realConsoleErrors.length,
    0,
    `Console errors: ${realConsoleErrors.join("; ")} | Failed URLs: ${failedUrls.join(", ")}`
  );

  console.log("ALL_VIDEO_E2E_CHECKS_PASSED");
} finally {
  if (browser) {
    await browser.close();
  }
  if (homyServer) {
    await new Promise((resolve) => homyServer.close(resolve));
  }
  if (mockVideoServer) {
    mockVideoServer.closeAllConnections?.();
    await new Promise((resolve) => mockVideoServer.close(resolve));
  }
  serverProc.kill("SIGTERM");
  fs.rmSync(dataDir, { recursive: true, force: true });
  fs.rmSync(mockVideoDir, { recursive: true, force: true });
}
