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
const port = 3861;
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

  const routesResp = await fetch(`${baseUrl}/api/routes`);
  const routes = await routesResp.json();
  const hasRealVideoRoute = routes.some((r) => r.visualMode === "video");
  assert(
    hasRealVideoRoute,
    `Expected at least one real streaming video route in starter library, got: ${routes.map((r) => `${r.id}:${r.visualMode}`).join(", ")}`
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
  await page.waitForSelector("header");
  await page.waitForSelector("li.route-card");
  await page.waitForTimeout(1000);
  await page.screenshot({
    path: path.join(screenshotDir, "01-home.png"),
    fullPage: false,
  });

  await page.getByRole("button", { name: /Ajouter des parcours/i }).click();
  await page.waitForSelector("dialog[open]");
  await page.waitForTimeout(1200);
  await page.screenshot({
    path: path.join(screenshotDir, "03-catalog-dialog.png"),
  });
  await page.keyboard.press("Escape");
  await page.waitForTimeout(200);

  await page.getByRole("button", { name: /Démarrer la sortie/i }).first().click();
  await page.waitForSelector("dialog[open]");
  await page.waitForTimeout(300);
  await page.screenshot({
    path: path.join(screenshotDir, "04-start-ride-dialog.png"),
  });
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Lièvre/i })
    .click();
  await page
    .locator("dialog[open]")
    .getByRole("button", { name: /Démarrer la sortie/i })
    .click();

  await page.waitForFunction(
    () => {
      const v = document.querySelector("video");
      return Boolean(v && v.readyState >= 2 && v.videoWidth >= 640 && v.currentTime > 0.2);
    },
    null,
    { timeout: 25000 }
  );
  await page.waitForTimeout(1200);

  const videoStats = await page.evaluate(() => {
    const v = document.querySelector("video");
    return v
      ? {
          src: v.currentSrc,
          readyState: v.readyState,
          videoWidth: v.videoWidth,
          videoHeight: v.videoHeight,
          currentTime: v.currentTime,
          playbackRate: v.playbackRate,
          paused: v.paused,
        }
      : null;
  });
  console.log("REAL_VIDEO_VERIFIED:", JSON.stringify(videoStats));
  assert(
    videoStats &&
      videoStats.src.startsWith("https://") &&
      videoStats.videoWidth >= 1000 &&
      videoStats.currentTime > 0.2,
    `Expected real remote HD cycling video playing, got: ${JSON.stringify(videoStats)}`
  );

  await page.screenshot({
    path: path.join(screenshotDir, "05-ride-video-cockpit.png"),
  });

  await page.keyboard.press("Space");
  await page.waitForTimeout(350);
  await page.screenshot({
    path: path.join(screenshotDir, "06-ride-paused.png"),
  });
  await page.getByRole("button", { name: /^Reprendre$/i }).click();
  await page.waitForTimeout(800);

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
  await page.waitForSelector("text=Col du Galibier");
  await page.waitForTimeout(300);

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
  await page.waitForTimeout(800);

  const panoStats = await page.evaluate(() => {
    const img = document.querySelector("img.streetview-image");
    return img
      ? { src: img.src, naturalWidth: img.naturalWidth, naturalHeight: img.naturalHeight }
      : null;
  });
  console.log("REAL_PANORAMAX_VERIFIED:", JSON.stringify(panoStats));
  assert(
    panoStats && panoStats.naturalWidth >= 400,
    `Expected real Panoramax photograph rendered, got: ${JSON.stringify(panoStats)}`
  );
  const streetBody = await page.textContent("body");
  assert(
    streetBody && !streetBody.includes("Vue panoramique en attente"),
    "Street view must render a real photo, not the waiting placeholder"
  );

  await page.screenshot({
    path: path.join(screenshotDir, "08-ride-streetview.png"),
  });

  assert.equal(pageErrors.length, 0, `Page errors: ${pageErrors.join("; ")}`);
  const realConsoleErrors = consoleErrors.filter(
    (e) => !e.includes("fonts.googleapis.com") && !e.includes("fonts.gstatic.com")
  );
  assert.equal(
    realConsoleErrors.length,
    0,
    `Console errors: ${realConsoleErrors.join("; ")}`
  );

  console.log("E2E_SUCCESS: Real HD streaming video AND real Panoramax photos verified.");
} finally {
  if (browser) {
    await browser.close();
  }
  serverProc.kill("SIGTERM");
  fs.rmSync(dataDir, { recursive: true, force: true });
}
