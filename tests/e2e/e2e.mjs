import assert from "node:assert/strict";
import { spawn } from "node:child_process";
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
try {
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
  page.on("response", (res) => {
    if (res.status() >= 400) {
      failedUrls.push(`${res.status()} ${res.url()}`);
    }
  });
  page.on("console", (msg) => {
    if (msg.type() === "error") {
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
  await page.locator("dialog[open]").getByRole("button", { name: /^France\b/i }).click();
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
  await page.locator("dialog[open]").getByRole("button", { name: /Téléchargement local/i }).click();
  await page.waitForTimeout(200);
  const localCount = await page.locator("dialog[open] li.catalog-row").count();
  assert(
    localCount >= 18,
    `Expected >= 18 downloadable Van Gestel RLV video routes, got ${localCount}`
  );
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
    `CATALOG_OK: ${catalogCount} total real video routes (${franceCatalogCount} in France, Pyrénées=${pyreneesCount}, Provence=${provenceCount}, ${localCount} Van Gestel RLVs, ${allWorkouts.length} workouts)`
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

  async function verifyVideoRide(routeLabel, screenshotName, fullCheck) {
    await page
      .locator("li.route-card", { hasText: routeLabel })
      .locator(".route-card-body")
      .click();
    await page.waitForSelector("dialog[open]");
    if (fullCheck) {
      await page.screenshot({ path: path.join(screenshotDir, "04-start-ride-dialog.png") });
      await page.locator("dialog[open]").getByRole("button", { name: /Lièvre/i }).click();
    }
    await page
      .locator("dialog[open]")
      .getByRole("button", { name: /Démarrer la sortie/i })
      .click();

    await page.waitForFunction(
      () => {
        const v = document.querySelector("video");
        return Boolean(v && v.readyState >= 3 && v.videoWidth >= 640 && v.currentTime > 0.25);
      },
      null,
      { timeout: 25000 }
    );

    const frameA = await page.screenshot({ clip: { x: 320, y: 240, width: 640, height: 320 } });
    const ticks = fullCheck ? 10 : 5;
    let prevTime = -1;
    let freezes = 0;
    let jumps = 0;
    let maxDrift = 0;
    let lastRate = 0;
    let videoRes = "";

    for (let i = 0; i < ticks; i++) {
      await page.waitForTimeout(500);
      const snap = await page.evaluate(async () => {
        const t = await fetch("/api/ride/telemetry").then((r) => r.json());
        const v = document.querySelector("video");
        const q = v && typeof v.getVideoPlaybackQuality === "function" ? v.getVideoPlaybackQuality() : null;
        return {
          vTarget: t.videoTargetSec,
          vTime: v ? v.currentTime : 0,
          vRate: v ? v.playbackRate : 0,
          w: v ? v.videoWidth : 0,
          h: v ? v.videoHeight : 0,
          dropped: q ? q.droppedVideoFrames : 0,
          total: q ? q.totalVideoFrames : 0,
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
    assert(!frameA.equals(frameB), `${routeLabel}: video frames must visually advance`);
    assert.equal(freezes, 0, `${routeLabel}: expected 0 freezes, got ${freezes}`);
    assert.equal(jumps, 0, `${routeLabel}: expected 0 jumps, got ${jumps}`);
    assert(maxDrift < 2.5, `${routeLabel}: expected maxDrift < 2.5s, got ${maxDrift.toFixed(2)}s`);

    if (fullCheck) {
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
        `${routeLabel}: live ride HUD must not expose .elevation-zoom-btn`
      );
      assert.equal(
        await page.locator(".minimap-controls").count(),
        0,
        `${routeLabel}: live ride HUD must not expose .minimap-controls`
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
        `${routeLabel}: Sprint 360 W must raise playbackRate (${lastRate.toFixed(2)} -> ${sprintRate.toFixed(2)})`
      );
      await page.getByRole("button", { name: /^Réduire$/i }).click();
      await page.waitForTimeout(150);
    }

    if (screenshotName) {
      await page.screenshot({ path: path.join(screenshotDir, screenshotName) });
    }
    console.log(
      `VIDEO_VERIFIED [${routeLabel}]: ${videoRes}, freezes=${freezes}, jumps=${jumps}, maxDrift=${maxDrift.toFixed(2)}s`
    );

    if (fullCheck) {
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

      await page
        .locator("li.route-card", { hasText: routeLabel })
        .locator(".route-card-body")
        .click();
      await page.waitForSelector("dialog[open]");
      const pbBtn = page.locator("dialog[open]").getByRole("button", { name: /Mon record/i });
      assert(await pbBtn.isDisabled(), "Mon record ghost should remain locked after partial ride");
      await page.keyboard.press("Escape");
      await page.waitForTimeout(200);
    } else {
      await fetch(`${baseUrl}/api/ride/finish`, { method: "POST" });
      await page.goto(baseUrl, { waitUntil: "networkidle" });
      await page.waitForSelector("li.route-card");
    }
  }

  async function verifyYouTubeVideoRide(routeLabel, screenshotName) {
    await page
      .locator("li.route-card", { hasText: routeLabel })
      .locator(".route-card-body")
      .click();
    await page.waitForSelector("dialog[open]");
    await page
      .locator("dialog[open]")
      .getByRole("button", { name: /Démarrer la sortie/i })
      .click();

    await page.waitForFunction(
      () => {
        const stage = document.querySelector(".video-stage[data-player-type='youtube']");
        if (!stage) return false;
        const state = stage.getAttribute("data-yt-state");
        const t = Number(stage.getAttribute("data-yt-time") || "0");
        return state === "1" && t > 24.5;
      },
      null,
      { timeout: 30000 }
    );

    await page.waitForFunction(
      () => {
        const tiles = Array.from(document.querySelectorAll("img.minimap-tile"));
        return tiles.length > 0 && tiles.some((img) => img.complete && img.naturalWidth > 0);
      },
      null,
      { timeout: 10000 }
    );
    assert.equal(
      await page.locator(".elevation-zoom-btn").count(),
      0,
      `${routeLabel}: live ride HUD must not expose .elevation-zoom-btn`
    );
    assert.equal(
      await page.locator(".minimap-controls").count(),
      0,
      `${routeLabel}: live ride HUD must not expose .minimap-controls`
    );

    const frameA = await page.screenshot({ clip: { x: 320, y: 240, width: 640, height: 320 } });
    const tStart = await page.evaluate(() =>
      Number(document.querySelector(".video-stage[data-player-type='youtube']")?.getAttribute("data-yt-time") || "0")
    );
    await page.waitForTimeout(3000);
    const snapEnd = await page.evaluate(() => {
      const stage = document.querySelector(".video-stage[data-player-type='youtube']");
      return {
        state: stage?.getAttribute("data-yt-state"),
        t: Number(stage?.getAttribute("data-yt-time") || "0"),
        rate: Number(stage?.getAttribute("data-yt-rate") || "0"),
      };
    });
    const frameB = await page.screenshot({ clip: { x: 320, y: 240, width: 640, height: 320 } });
    assert.equal(snapEnd.state, "1", `${routeLabel}: YouTube HD player must remain playing`);
    assert(
      snapEnd.t > tStart + 0.8,
      `${routeLabel}: YouTube HD time must advance (${tStart.toFixed(2)}s -> ${snapEnd.t.toFixed(2)}s)`
    );
    assert(!frameA.equals(frameB), `${routeLabel}: YouTube HD video frames must visually advance`);

    if (screenshotName) {
      await page.screenshot({ path: path.join(screenshotDir, screenshotName) });
    }
    console.log(
      `YOUTUBE_HD_VERIFIED [${routeLabel}]: t=${tStart.toFixed(1)}s->${snapEnd.t.toFixed(1)}s, rate=${snapEnd.rate.toFixed(2)}x`
    );

    await fetch(`${baseUrl}/api/ride/finish`, { method: "POST" });
    await page.goto(baseUrl, { waitUntil: "networkidle" });
    await page.waitForSelector("li.route-card");
  }

  await verifyVideoRide("Landes de Gascogne", "05-ride-video-cockpit.png", true);
  await verifyVideoRide("Valdrôme 1", "08-ride-valdrome-video.png", false);
  await verifyVideoRide("Col de Pennes", "09-ride-col-de-pennes-zipstream.png", false);
  await verifyYouTubeVideoRide("Alpe d'Huez", "10-ride-alpe-dhuez-youtube-hd.png");
  await verifyYouTubeVideoRide("Mont Ventoux par Bédoin", "11-ride-ventoux-youtube-hd.png");

  const installRes = await fetch(`${baseUrl}/api/catalog/install`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ catalogId: "yt-aspin-arreau" }),
  });
  assert.equal(installRes.status, 200, "1-click install of French YouTube HD climb must succeed");
  const installedAspin = await installRes.json();
  assert.equal(installedAspin.id, "yt-aspin-arreau");
  assert.equal(installedAspin.country, "France");
  console.log(`CATALOG_INSTALL_OK: ${installedAspin.name} (${(installedAspin.distanceM / 1000).toFixed(1)} km, +${Math.round(installedAspin.elevationGainM)} m)`);

  await page
    .locator("li.route-card", { hasText: "Valdrôme 1" })
    .locator(".route-card-body")
    .click();
  await page.waitForSelector("dialog[open]");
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
    { timeout: 25000 }
  );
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
  await page
    .locator("li.route-card", { hasText: "Landes de Gascogne" })
    .locator(".route-card-body")
    .click();
  await page.waitForSelector("dialog[open]");
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Démarrer la sortie/i })
    .click();
  await page.waitForSelector(".hud-primary-speed", { timeout: 15000 });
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
    `AUTOPAUSE_SUMMARY_OK: pauseCount=${pauseRide.pauseCount}, pausedSec=${pauseRide.pausedSec.toFixed(2)}s, durationSec=${pauseRide.durationSec.toFixed(2)}s`
  );

  async function verifyZeroSpeedStationaryVideo(routeLabel, playerType) {
    await page.goto(baseUrl, { waitUntil: "networkidle" });
    await page.waitForSelector("li.route-card");
    await fetch(`${baseUrl}/api/simulator/input`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ powerW: 0, cadenceRpm: 0, heartRateBpm: 95 }),
    });
    await page.waitForTimeout(250);

    await page
      .locator("li.route-card", { hasText: routeLabel })
      .locator(".route-card-body")
      .click();
    await page.waitForSelector("dialog[open]");
    await page
      .locator("dialog[open]")
      .getByRole("button", { name: /Démarrer la sortie/i })
      .click();
    await page.waitForSelector(".hud-primary-speed", { timeout: 15000 });
    if (playerType === "youtube") {
      await page.waitForSelector(".video-stage[data-player-type='youtube'] iframe", {
        timeout: 15000,
      });
    } else {
      await page.waitForSelector("video", { timeout: 15000 });
    }
    await page.waitForTimeout(2500);

    const stationaryTel = await fetch(`${baseUrl}/api/ride/telemetry`).then((r) => r.json());
    assert.equal(
      stationaryTel.speedKmh,
      0,
      `${routeLabel}: speedKmh must stay 0 without pedaling, got ${stationaryTel.speedKmh}`
    );
    assert.equal(
      stationaryTel.distanceM,
      0,
      `${routeLabel}: distanceM must stay 0 without pedaling, got ${stationaryTel.distanceM}`
    );

    if (playerType === "mp4") {
      const mp4Snap = await page.evaluate(() => {
        const v = document.querySelector("video");
        return {
          exists: Boolean(v),
          paused: v ? v.paused : false,
          currentTime: v ? v.currentTime : -1,
        };
      });
      assert(mp4Snap.exists, `${routeLabel}: MP4 video element must exist`);
      assert.equal(
        mp4Snap.paused,
        true,
        `${routeLabel}: MP4 video must remain paused at 0 km/h`
      );
      assert(
        mp4Snap.currentTime < 0.5,
        `${routeLabel}: MP4 currentTime must stay < 0.5s at 0 km/h, got ${mp4Snap.currentTime}`
      );
    } else {
      const ytState = await page.evaluate(() => {
        const stage = document.querySelector(".video-stage[data-player-type='youtube']");
        return Number(stage?.getAttribute("data-yt-state") ?? "-1");
      });
      assert.notEqual(
        ytState,
        1,
        `${routeLabel}: YouTube player must not auto-play at 0 km/h (ytState=${ytState})`
      );
    }

    await fetch(`${baseUrl}/api/simulator/input`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ powerW: 280, cadenceRpm: 88, heartRateBpm: 145 }),
    });

    if (playerType === "mp4") {
      await page.waitForFunction(
        () => {
          const v = document.querySelector("video");
          return Boolean(v && !v.paused && v.currentTime > 0.25);
        },
        null,
        { timeout: 15000 }
      );
    } else {
      await page.waitForFunction(
        () => {
          const stage = document.querySelector(".video-stage[data-player-type='youtube']");
          return stage?.getAttribute("data-yt-state") === "1";
        },
        null,
        { timeout: 20000 }
      );
      const tBefore = await page.evaluate(() =>
        Number(
          document
            .querySelector(".video-stage[data-player-type='youtube']")
            ?.getAttribute("data-yt-time") || "0"
        )
      );
      await page.waitForTimeout(3000);
      const ytAfter = await page.evaluate(() => {
        const stage = document.querySelector(".video-stage[data-player-type='youtube']");
        return {
          state: Number(stage?.getAttribute("data-yt-state") ?? "-1"),
          t: Number(stage?.getAttribute("data-yt-time") || "0"),
        };
      });
      assert.equal(
        ytAfter.state,
        1,
        `${routeLabel}: YouTube player must play once pedaling starts (ytState=${ytAfter.state})`
      );
      assert(
        ytAfter.t > tBefore + 0.4,
        `${routeLabel}: YouTube time must advance after pedaling starts (${tBefore.toFixed(2)}s -> ${ytAfter.t.toFixed(2)}s)`
      );
    }

    console.log(`ZERO_SPEED_STATIONARY_OK [${routeLabel}] (${playerType})`);
    await fetch(`${baseUrl}/api/ride/finish`, { method: "POST" });
  }

  await verifyZeroSpeedStationaryVideo("Landes de Gascogne", "mp4");
  await verifyZeroSpeedStationaryVideo("Alpe d'Huez", "youtube");

  assert.equal(pageErrors.length, 0, `Page errors: ${pageErrors.join("; ")}`);
  const realConsoleErrors = consoleErrors.filter(
    (e) =>
      !e.includes("fonts.googleapis.com") &&
      !e.includes("fonts.gstatic.com") &&
      !e.includes("youtube.com") &&
      !e.includes("ytimg.com")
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
  serverProc.kill("SIGTERM");
  fs.rmSync(dataDir, { recursive: true, force: true });
}
