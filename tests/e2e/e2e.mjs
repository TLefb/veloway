import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { chromium } from "playwright-core";

const repoRoot = path.resolve(import.meta.dirname, "..", "..");
const frontendDist = path.join(repoRoot, "frontend", "dist");
const screenshotDir =
  process.env.VELOWAY_SCREENSHOT_DIR ||
  path.join(repoRoot, "tests", "e2e", "screenshots");
fs.mkdirSync(screenshotDir, { recursive: true });

const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "veloway-e2e-"));
const port = 3863;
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
try {
  await waitForServer(baseUrl);

  const routes = await fetch(`${baseUrl}/api/routes`).then((r) => r.json());
  const videoRoutes = routes.filter((r) => r.visualMode === "video");
  const streetRoutes = routes.filter((r) => r.visualMode === "streetview");
  assert(
    videoRoutes.length >= 2,
    `Expected >= 2 real HD video starter routes, got ${videoRoutes.length}`
  );
  assert(
    streetRoutes.length >= 3,
    `Expected >= 3 Panoramax starter routes (Alpe, Galibier, Corniche), got ${streetRoutes.length}`
  );
  console.log(
    `STARTER_ROUTES_OK: ${videoRoutes.length} HD video + ${streetRoutes.length} Panoramax routes`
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

  const firstCardTag = await page
    .locator("li.route-card")
    .first()
    .locator(".tag-chip")
    .textContent();
  assert(
    firstCardTag && firstCardTag.includes("Vidéo HD"),
    `Expected Vidéo HD routes listed first, got first card tag: ${firstCardTag}`
  );
  await page.screenshot({ path: path.join(screenshotDir, "01-home.png") });

  await page
    .locator("li.route-card", { hasText: "Menglonnais" })
    .locator("button.fav-btn")
    .click();
  await page.waitForTimeout(250);
  await page.getByRole("button", { name: /^Favoris/i }).click();
  await page.waitForTimeout(200);
  const favCards = await page.locator("li.route-card").count();
  assert.equal(favCards, 1, "Favoris filter should display exactly 1 favorited route");
  await page
    .locator("li.route-card", { hasText: "Menglonnais" })
    .locator("button.fav-btn")
    .click();
  await page.getByRole("button", { name: /^Tous/i }).click();
  await page.waitForTimeout(200);

  await page.getByRole("button", { name: /Réglages/i }).click();
  await page.waitForSelector("dialog[open]");
  await page.screenshot({ path: path.join(screenshotDir, "02-settings-dialog.png") });
  await page.locator("dialog[open]").getByLabel(/Prénom/i).fill("Papa");
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Enregistrer les réglages/i })
    .click();
  await page.waitForTimeout(250);
  const savedProfile = await fetch(`${baseUrl}/api/profile`).then((r) => r.json());
  assert.equal(savedProfile.riderName, "Papa", "Profile changes must persist");

  await page
    .locator("li.route-card", { hasText: "Landes de Gascogne" })
    .locator(".route-card-body")
    .click();
  await page.waitForSelector("dialog[open]");
  await page.screenshot({ path: path.join(screenshotDir, "04-start-ride-dialog.png") });
  await page.locator("dialog[open]").getByRole("button", { name: /Lièvre/i }).click();
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Démarrer la sortie/i })
    .click();

  await page.waitForFunction(
    () => {
      const v = document.querySelector("video");
      return Boolean(v && v.readyState >= 3 && v.videoWidth >= 1000 && v.currentTime > 0.2);
    },
    null,
    { timeout: 25000 }
  );

  const frameA = await page.screenshot({ clip: { x: 320, y: 240, width: 640, height: 320 } });
  let prevTime = -1;
  let freezes = 0;
  let jumps = 0;
  let maxDrift = 0;
  let baselineRate = 0;

  for (let i = 0; i < 10; i++) {
    await page.waitForTimeout(500);
    const snap = await page.evaluate(async () => {
      const t = await fetch("/api/ride/telemetry").then((r) => r.json());
      const v = document.querySelector("video");
      return {
        speedKmh: t.speedKmh,
        vTarget: t.videoTargetSec,
        vTime: v ? v.currentTime : 0,
        vRate: v ? v.playbackRate : 0,
        vPaused: v ? v.paused : true,
        vWidth: v ? v.videoWidth : 0,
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
    baselineRate = snap.vRate;
  }

  const frameB = await page.screenshot({ clip: { x: 320, y: 240, width: 640, height: 320 } });
  assert(!frameA.equals(frameB), "Video frames 5 seconds apart MUST visually differ (not frozen!)");
  assert.equal(freezes, 0, `Expected 0 video freezes, got ${freezes}`);
  assert.equal(jumps, 0, `Expected 0 video jumps, got ${jumps}`);
  assert(
    maxDrift < 1.2,
    `P-controller should keep video drift < 1.2s, observed maxDrift=${maxDrift.toFixed(2)}s`
  );

  await page.getByRole("button", { name: /^Ouvrir$/i }).click();
  await page.waitForTimeout(150);
  await page.getByRole("button", { name: /Sprint 360 W/i }).click();
  await page.waitForTimeout(3000);
  const sprintSnap = await page.evaluate(async () => {
    const t = await fetch("/api/ride/telemetry").then((r) => r.json());
    const v = document.querySelector("video");
    return { speedKmh: t.speedKmh, vRate: v ? v.playbackRate : 0 };
  });
  assert(
    sprintSnap.vRate > baselineRate,
    `Sprint 360 W should raise playbackRate (${baselineRate.toFixed(2)} -> ${sprintSnap.vRate.toFixed(2)})`
  );
  console.log(
    `VIDEO_CONTINUITY_OK: freezes=${freezes}, jumps=${jumps}, maxDrift=${maxDrift.toFixed(2)}s, rate ${baselineRate.toFixed(2)} -> ${sprintSnap.vRate.toFixed(2)}`
  );

  await page.getByRole("button", { name: /^Réduire$/i }).click();
  await page.waitForTimeout(150);
  await page.screenshot({ path: path.join(screenshotDir, "05-ride-video-cockpit.png") });

  await page.keyboard.press("Space");
  await page.waitForTimeout(350);
  const videoPausedOnPause = await page.evaluate(() => {
    const v = document.querySelector("video");
    return Boolean(v && v.paused);
  });
  assert(videoPausedOnPause, "Space pause must pause HTML5 video");
  await page.screenshot({ path: path.join(screenshotDir, "06-ride-paused.png") });
  await page.getByRole("button", { name: /^Reprendre$/i }).click();
  await page.waitForTimeout(700);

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

  await page.getByRole("button", { name: /^Historique/i }).click();
  await page.waitForTimeout(250);
  const histCount = await page.locator(".history-row").count();
  assert(histCount >= 1, "Historique tab should show completed ride");
  await page.getByRole("button", { name: /^Tous/i }).click();
  await page.waitForTimeout(200);

  await page
    .locator("li.route-card", { hasText: "Landes de Gascogne" })
    .locator(".route-card-body")
    .click();
  await page.waitForSelector("dialog[open]");
  const pbBtn = page.locator("dialog[open]").getByRole("button", { name: /Mon record/i });
  assert(!(await pbBtn.isDisabled()), "Mon record ghost should be unlocked after first ride");
  await page.keyboard.press("Escape");
  await page.waitForTimeout(200);

  await page
    .locator("li.route-card", { hasText: "Col du Galibier" })
    .locator(".route-card-body")
    .click();
  await page.waitForSelector("dialog[open]");
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Démarrer la sortie/i })
    .click();

  await page.waitForFunction(
    () => {
      const img = document.querySelector("img.streetview-image");
      return Boolean(img && img.complete && img.naturalWidth >= 400);
    },
    null,
    { timeout: 20000 }
  );

  await page.getByRole("button", { name: /^Ouvrir$/i }).click();
  await page.waitForTimeout(100);
  await page.getByRole("button", { name: /Sprint 360 W/i }).click();
  await page.getByRole("button", { name: /^Réduire$/i }).click();

  const distinctPanos = new Set();
  const observedScales = new Set();
  for (let i = 0; i < 20; i++) {
    await page.waitForTimeout(500);
    const sv = await page.evaluate(() => {
      const active = document.querySelector(".streetview-layer--active");
      const img = active ? active.querySelector("img.streetview-image") : null;
      return {
        src: img ? img.src : null,
        w: img ? img.naturalWidth : 0,
        transform: active ? active.style.transform : "",
      };
    });
    if (sv.src && sv.w >= 400) {
      distinctPanos.add(sv.src);
    }
    if (sv.transform) {
      observedScales.add(sv.transform);
    }
  }

  console.log(
    `PANORAMAX_CONTINUITY_OK: distinctPanos=${distinctPanos.size}, distinctScales=${observedScales.size}`
  );
  assert(
    distinctPanos.size >= 3,
    `Dense 10m Panoramax should advance through >= 3 distinct road photos in 10s at 360W, got ${distinctPanos.size}`
  );
  assert(
    observedScales.size >= 4,
    `Distance-driven zoom should continuously update scale, got ${observedScales.size}`
  );
  const svBody = await page.textContent("body");
  assert(
    svBody && !svBody.includes("Vue panoramique en attente"),
    "Must never display empty waiting placeholder on Panoramax col"
  );
  await page.screenshot({ path: path.join(screenshotDir, "08-ride-streetview.png") });

  await fetch(`${baseUrl}/api/ride/finish`, { method: "POST" });
  await page.goto(baseUrl, { waitUntil: "networkidle" });
  await page.waitForSelector("li.route-card");

  await page.getByRole("button", { name: /Ajouter des parcours/i }).click();
  await page.waitForSelector("dialog[open]");
  await page.waitForTimeout(1200);
  await page.screenshot({ path: path.join(screenshotDir, "03-catalog-dialog.png") });
  const laonRow = page.locator("li.catalog-row", { hasText: "Laon" }).first();
  if ((await laonRow.count()) > 0) {
    await laonRow.getByRole("button", { name: /Installer/i }).click();
    await page.waitForFunction(
      () => {
        const rows = Array.from(document.querySelectorAll("li.catalog-row"));
        const laon = rows.find((el) => el.textContent && el.textContent.includes("Laon"));
        return Boolean(laon && laon.textContent.includes("Installé"));
      },
      null,
      { timeout: 25000 }
    );
    console.log("CATALOG_INSTALL_OK: Laon – Paris installed in 1 click");
  }

  await page.locator("dialog[open]").getByRole("tab", { name: /Importer un GPX/i }).click();
  await page.waitForTimeout(200);
  const gpxSample = `<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1"><trk><name>Test Col</name><trkseg>
<trkpt lat="45.0353" lon="6.4050"><ele>2057</ele></trkpt>
<trkpt lat="45.0380" lon="6.4015"><ele>2090</ele></trkpt>
<trkpt lat="45.0410" lon="6.4000"><ele>2135</ele></trkpt>
<trkpt lat="45.0450" lon="6.4025"><ele>2190</ele></trkpt>
</trkseg></trk></gpx>`;
  const gpxPath = path.join(dataDir, "test-upload.gpx");
  fs.writeFileSync(gpxPath, gpxSample);
  await page.locator('dialog[open] input[type="file"]').setInputFiles(gpxPath);
  await page.locator("dialog[open]").getByLabel(/Nom du parcours/i).fill("Montée Test GPX");
  await page
    .locator('dialog[open] button[type="submit"]')
    .click();
  await page.waitForSelector("text=Montée Test GPX", { timeout: 15000 });
  console.log("GPX_IMPORT_OK: Custom GPX imported via UI");

  assert.equal(pageErrors.length, 0, `Page errors: ${pageErrors.join("; ")}`);
  const realConsoleErrors = consoleErrors.filter(
    (e) => !e.includes("fonts.googleapis.com") && !e.includes("fonts.gstatic.com")
  );
  assert.equal(
    realConsoleErrors.length,
    0,
    `Console errors: ${realConsoleErrors.join("; ")}`
  );

  console.log("ALL_E2E_CHECKS_PASSED");
} finally {
  if (browser) {
    await browser.close();
  }
  serverProc.kill("SIGTERM");
  fs.rmSync(dataDir, { recursive: true, force: true });
}
