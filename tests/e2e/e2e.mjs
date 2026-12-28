import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { chromium } from "playwright-core";

const repoRoot = path.resolve(import.meta.dirname, "..", "..");
const frontendDist = path.join(repoRoot, "frontend", "dist");
const screenshotDir = process.env.VELOWAY_SCREENSHOT_DIR || path.join(repoRoot, "tests", "e2e", "screenshots");
fs.mkdirSync(screenshotDir, { recursive: true });

const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "veloway-e2e-"));
const port = 3859;
const baseUrl = `http://127.0.0.1:${port}`;

function findHeadlessChrome() {
  const candidates = [
    process.env.PLAYWRIGHT_CHROME_PATH,
    "/home/thibault/.cache/ms-playwright/chromium_headless_shell-1243/chrome-headless-shell-linux64/chrome-headless-shell",
    "/home/thibault/.cache/ms-playwright/chromium-1243/chrome-linux64/chrome",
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

async function waitForServer(url, timeoutMs = 45000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(`${url}/api/routes`);
      if (res.ok) {
        return;
      }
    } catch {
    }
    await new Promise((r) => setTimeout(r, 300));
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
  },
);

let serverLogs = "";
serverProc.stdout.on("data", (d) => {
  serverLogs += d.toString();
});
serverProc.stderr.on("data", (d) => {
  serverLogs += d.toString();
});

let browser;
try {
  await waitForServer(baseUrl);

  const executablePath = findHeadlessChrome();
  browser = await chromium.launch({
    headless: true,
    executablePath,
    args: ["--no-sandbox", "--disable-gpu-sandbox", "--autoplay-policy=no-user-gesture-required"],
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
  await page.waitForSelector("text=Alpe d'Huez");
  await page.waitForTimeout(500);
  await page.screenshot({ path: path.join(screenshotDir, "01-home.png"), fullPage: false });

  const bodyText = await page.textContent("body");
  assert(bodyText && bodyText.includes("Veloway"), "Home should render Veloway wordmark");
  assert(bodyText.includes("Alpe d'Huez"), "Home should list Alpe d'Huez demo route");
  assert(bodyText.includes("Corniche d'Or"), "Home should list Corniche d'Or demo route");
  assert(bodyText.includes("Col du Galibier"), "Home should list Col du Galibier demo route");

  await page.getByRole("button", { name: /Réglages/i }).click();
  await page.waitForSelector("dialog[open]");
  await page.waitForTimeout(250);
  await page.screenshot({ path: path.join(screenshotDir, "02-settings-dialog.png") });
  await page.keyboard.press("Escape");
  await page.waitForTimeout(200);
  const openDialogsAfterEsc = await page.locator("dialog[open]").count();
  assert.equal(openDialogsAfterEsc, 0, "Escape should close native settings dialog");

  await page.getByRole("button", { name: /Ajouter des parcours/i }).click();
  await page.waitForSelector("dialog[open]");
  await page.waitForTimeout(600);
  await page.screenshot({ path: path.join(screenshotDir, "03-catalog-dialog.png") });
  await page.keyboard.press("Escape");
  await page.waitForTimeout(200);

  await page.getByRole("button", { name: /Démarrer la sortie/i }).first().click();
  await page.waitForSelector("dialog[open]");
  await page.waitForTimeout(300);
  await page.screenshot({ path: path.join(screenshotDir, "04-start-ride-dialog.png") });

  await page.locator("dialog[open]").getByRole("button", { name: /Lièvre/i }).click();
  await page.waitForTimeout(150);
  await page.locator("dialog[open]").getByRole("button", { name: /Démarrer la sortie/i }).click();

  await page.waitForTimeout(1800);
  await page.screenshot({ path: path.join(screenshotDir, "05-ride-video-cockpit.png") });

  const rideText = await page.textContent("body");
  assert(rideText && rideText.includes("km/h"), "Ride cockpit should show speed unit");
  assert(rideText.includes("W"), "Ride cockpit should show watts");
  assert(rideText.includes("bpm"), "Ride cockpit should show Polar H10 heart rate");

  const videoStats = await page.evaluate(() => {
    const v = document.querySelector("video");
    if (!v) return null;
    return { readyState: v.readyState, playbackRate: v.playbackRate, src: v.currentSrc };
  });
  assert(videoStats && videoStats.src.includes("video.mp4"), `Expected real video.mp4 playing, got: ${JSON.stringify(videoStats)}`);

  await page.keyboard.press("Space");
  await page.waitForTimeout(350);
  await page.screenshot({ path: path.join(screenshotDir, "06-ride-paused.png") });

  const resumeCount = await page.getByRole("button", { name: /^Reprendre$/i }).count();
  assert.equal(resumeCount, 1, "Pause overlay should show a single Reprendre button");
  await page.getByRole("button", { name: /^Reprendre$/i }).click();
  await page.waitForTimeout(1000);

  await page.mouse.move(640, 400);
  await page.waitForTimeout(200);
  await page.getByRole("button", { name: /Terminer/i }).first().click();
  await page.waitForSelector("dialog[open]");
  await page.locator("dialog[open]").getByRole("button", { name: /Terminer la sortie/i }).click();

  await page.waitForSelector("text=Retour aux parcours", { timeout: 10000 });
  await page.waitForTimeout(400);
  await page.screenshot({ path: path.join(screenshotDir, "07-summary.png") });

  const summaryText = await page.textContent("body");
  assert(summaryText && summaryText.includes("Nouveau record personnel"), "First completed ride should be personal best");

  await page.getByRole("button", { name: /Retour aux parcours/i }).click();
  await page.waitForSelector("text=Corniche d'Or");
  await page.waitForTimeout(300);

  await page.locator("li.route-card", { hasText: "Corniche d'Or" }).locator(".route-card-body").click();
  await page.waitForSelector("dialog[open]");
  await page.locator("dialog[open]").getByRole("button", { name: /Démarrer la sortie/i }).click();
  await page.waitForTimeout(1200);
  await page.screenshot({ path: path.join(screenshotDir, "08-ride-streetview.png") });

  assert.equal(pageErrors.length, 0, `Unexpected page errors: ${pageErrors.join("; ")}`);
  const realConsoleErrors = consoleErrors.filter((e) => !e.includes("fonts.googleapis.com") && !e.includes("fonts.gstatic.com"));
  assert.equal(realConsoleErrors.length, 0, `Unexpected console errors: ${realConsoleErrors.join("; ")}`);

  console.log("E2E_SUCCESS: All 8 screens verified with 0 page/console errors.");
} finally {
  if (browser) {
    await browser.close();
  }
  serverProc.kill("SIGTERM");
  fs.rmSync(dataDir, { recursive: true, force: true });
}
