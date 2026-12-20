#!/usr/bin/env node
// Renders the architecture slides (slides/NN-*.html) to 3840x2160 PNGs next to this file.
//
//   node docs/architecture/generate.mjs            all slides
//   node docs/architecture/generate.mjs 03 07      some of them
//
// Needs Playwright (`playwright` or `playwright-core`) and a Chromium, kept outside the repo:
//   mkdir -p /tmp/arch-render && (cd /tmp/arch-render && npm i playwright-core)
//   ARCH_RENDER_DIR=/tmp/arch-render CHROME_PATH=/usr/bin/google-chrome-stable node docs/architecture/generate.mjs
// With no CHROME_PATH the Chromium of Playwright is used (`npx playwright install chromium`).
// Fonts: Inter and JetBrains Mono, installed on the system. A slide whose layout check finds a problem (text that
// overflows, a connector across a card, a missing font) is reported, and the exit code is 1.

import { existsSync, readdirSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const slidesDir = join(here, "slides");

async function chromium() {
  for (const name of ["playwright", "playwright-core"]) {
    try {
      return (await import(name)).chromium;
    } catch {}
  }
  const require = createRequire(join(process.env.ARCH_RENDER_DIR || "/tmp/arch-render", "package.json"));
  for (const name of ["playwright", "playwright-core"]) {
    try {
      return require(name).chromium;
    } catch {}
  }
  throw new Error("Playwright not found: npm i playwright-core in $ARCH_RENDER_DIR (default /tmp/arch-render)");
}

function chrome() {
  if (process.env.CHROME_PATH) return process.env.CHROME_PATH;
  const known = [
    "/usr/bin/google-chrome-stable",
    "/usr/bin/chromium",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  ];
  return known.find((p) => existsSync(p));
}

const wanted = process.argv.slice(2);
const slides = readdirSync(slidesDir)
  .filter((f) => /^\d\d-.*\.html$/.test(f))
  .filter((f) => !wanted.length || wanted.some((w) => f.startsWith(w)))
  .sort();

const browser = await (await chromium()).launch({ executablePath: chrome() });
const context = await browser.newContext({ viewport: { width: 1920, height: 1080 }, deviceScaleFactor: 2 });
let failed = 0;
for (const file of slides) {
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(pathToFileURL(join(slidesDir, file)).href);
  await page.waitForFunction(() => document.body.dataset.ready === "1", null, { timeout: 15000 });
  const problems = [...errors, ...(await page.evaluate(() => window.__qa()))];
  const out = join(here, file.replace(/\.html$/, ".png"));
  await page.screenshot({ path: out, clip: { x: 0, y: 0, width: 1920, height: 1080 }, scale: "device" });
  console.log(`${problems.length ? "FAIL" : "ok  "} ${file.replace(/\.html$/, ".png")}`);
  for (const p of problems) console.log(`     ${p}`);
  failed += problems.length > 0;
  await page.close();
}
await browser.close();
process.exit(failed ? 1 : 0);
