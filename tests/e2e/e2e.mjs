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
try {
  await waitForServer(baseUrl);

  const routes = await fetch(`${baseUrl}/api/routes`).then((r) => r.json());
  assert(
    routes.length >= 12,
    `Expected >= 12 starter HD video routes, got ${routes.length}`
  );
  const nonVideo = routes.filter((r) => r.visualMode !== "video");
  assert.equal(
    nonVideo.length,
    0,
    `Expected 100% video routes in starter library, found non-video: ${nonVideo.map((r) => r.id).join(", ")}`
  );
  console.log(`STARTER_LIBRARY_OK: ${routes.length}/13 real HD video routes ready`);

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
  await page.screenshot({ path: path.join(screenshotDir, "02-settings-dialog.png") });
  await page.locator("dialog[open]").getByLabel(/Prénom/i).fill("Papa");
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Enregistrer les réglages/i })
    .click();
  await page.waitForTimeout(250);
  const savedProfile = await fetch(`${baseUrl}/api/profile`).then((r) => r.json());
  assert.equal(savedProfile.riderName, "Papa", "Profile changes must persist");

  await page.getByRole("button", { name: /Ajouter des parcours/i }).click();
  await page.waitForSelector("dialog[open]");
  await page.waitForTimeout(1200);
  const catalogCount = await page.locator("dialog[open] li.catalog-row").count();
  assert(
    catalogCount >= 30,
    `Expected >= 30 real video routes in catalog, got ${catalogCount}`
  );
  await page.screenshot({ path: path.join(screenshotDir, "03-catalog-dialog.png") });
  await page.locator("dialog[open]").getByRole("button", { name: /Téléchargement local/i }).click();
  await page.waitForTimeout(200);
  const localCount = await page.locator("dialog[open] li.catalog-row").count();
  assert(
    localCount >= 18,
    `Expected >= 18 downloadable Van Gestel RLV video routes, got ${localCount}`
  );
  await page.locator("dialog[open]").getByRole("tab", { name: /Ajouter une vidéo/i }).click();
  await page.waitForTimeout(200);
  await page.keyboard.press("Escape");
  await page.waitForTimeout(200);
  console.log(`CATALOG_OK: ${catalogCount} total real video routes (${localCount} downloadable Van Gestel RLVs)`);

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
    assert(!frameA.equals(frameB), `${routeLabel}: video frames must visually advance`);
    assert.equal(freezes, 0, `${routeLabel}: expected 0 freezes, got ${freezes}`);
    assert.equal(jumps, 0, `${routeLabel}: expected 0 jumps, got ${jumps}`);
    assert(maxDrift < 2.0, `${routeLabel}: expected maxDrift < 2.0s, got ${maxDrift.toFixed(2)}s`);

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

      await page.getByRole("button", { name: /^Ouvrir$/i }).click();
      await page.waitForTimeout(100);
      await page.getByRole("button", { name: /Sprint 360 W/i }).click();
      await page.waitForTimeout(2500);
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
      assert(!(await pbBtn.isDisabled()), "Mon record ghost should be unlocked");
      await page.keyboard.press("Escape");
      await page.waitForTimeout(200);
    } else {
      await fetch(`${baseUrl}/api/ride/finish`, { method: "POST" });
      await page.goto(baseUrl, { waitUntil: "networkidle" });
      await page.waitForSelector("li.route-card");
    }
  }

  await verifyVideoRide("Landes de Gascogne", "05-ride-video-cockpit.png", true);
  await verifyVideoRide("Menglonnais", "08-ride-vercors-video.png", false);
  await verifyVideoRide("Lago del Sambuco", "09-ride-alps-video.png", false);
  await verifyVideoRide("Nienstedter Pass", null, false);

  assert.equal(pageErrors.length, 0, `Page errors: ${pageErrors.join("; ")}`);
  const realConsoleErrors = consoleErrors.filter(
    (e) => !e.includes("fonts.googleapis.com") && !e.includes("fonts.gstatic.com")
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
  serverProc.kill("SIGTERM");
  fs.rmSync(dataDir, { recursive: true, force: true });
}
