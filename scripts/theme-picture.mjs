#!/usr/bin/env node
// The picture of a preset in the admin's gallery: the top of the home page of a running shop that
// shows the preset, 640 x 480, WebP (docs/decisions/theme-presets.md, section 4).
//   node scripts/theme-picture.mjs <preset key> [shop url]
import { writeFile } from "node:fs/promises";
import { createRequire } from "node:module";

const require = createRequire(new URL("../e2e/package.json", import.meta.url));
const { chromium } = require("@playwright/test");

const [key, shop = "http://demo.localhost:8080"] = process.argv.slice(2);
if (!/^[a-z][a-z0-9-]{0,31}$/.test(key ?? "")) {
  console.error("usage: node scripts/theme-picture.mjs <preset key> [shop url]");
  process.exit(2);
}
const file = new URL(`../themes/conversion/public/presets/${key}.webp`, import.meta.url);

const browser = await chromium.launch();
const context = await browser.newContext({
  viewport: { width: 1280, height: 960 },
  reducedMotion: "reduce",
});
await context.addCookies([{ name: "consent", value: "", url: shop }]);
const page = await context.newPage();
const response = await page.goto(shop, { waitUntil: "networkidle" });
if (!response?.ok()) throw new Error(`${shop} answers ${response?.status()}`);
const shot = (await page.screenshot({ type: "png" })).toString("base64");
await page.goto("about:blank");
const webp = await page.evaluate(async (png) => {
  const img = new Image();
  img.src = `data:image/png;base64,${png}`;
  await img.decode();
  const canvas = document.createElement("canvas");
  [canvas.width, canvas.height] = [640, 480];
  const paint = canvas.getContext("2d");
  paint.imageSmoothingQuality = "high";
  paint.drawImage(img, 0, 0, 640, 480);
  return canvas.toDataURL("image/webp", 0.82).split(",")[1];
}, shot);
await browser.close();
await writeFile(file, Buffer.from(webp, "base64"));
console.log(`${file.pathname}: ${Math.round((webp.length * 3) / 4 / 1024)} kB`);
