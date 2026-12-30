#!/usr/bin/env node
import { mkdir, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { componentPage } from "./lib/component-page.mjs";
import { BUILT_IN_SAMPLES, SAMPLES, shop } from "./lib/component-samples.mjs";

const require = createRequire(new URL("../e2e/package.json", import.meta.url));
const { chromium } = require("@playwright/test");

const out = new URL("../apps/admin/src/assets/sections/", import.meta.url);
const SIZE = { width: 960, height: 600 };
const sections = [
  ...Object.entries(BUILT_IN_SAMPLES).map(([type, content]) => ({ id: type, type, ...content })),
  ...Object.entries(SAMPLES).map(([component, settings]) => ({
    id: component,
    type: "component",
    component,
    settings,
  })),
];
const asked = process.argv.slice(2);
const keys = sections.map((s) => s.id).filter((key) => !asked.length || asked.includes(key));

await mkdir(out, { recursive: true });
const server = await componentPage("zaklad", { shop, sections });
const browser = await chromium.launch();
try {
  const shoot = async (key) => {
    const page = await browser.newPage({ viewport: SIZE, reducedMotion: "reduce" });
    const answer = await page.goto(`${server.url}?only=${key}`, { waitUntil: "networkidle" });
    if (!answer.ok()) throw new Error(`${key}: ${await page.title()}`);
    const png = (await page.locator("main > section").screenshot()).toString("base64");
    const webp = await page.evaluate(async (data) => {
      const img = new Image();
      img.src = `data:image/png;base64,${data}`;
      await img.decode();
      const canvas = Object.assign(document.createElement("canvas"), { width: 480, height: 300 });
      const paint = canvas.getContext("2d");
      paint.fillStyle = "#fff";
      paint.fillRect(0, 0, 480, 300);
      paint.imageSmoothingQuality = "high";
      const scale = Math.min(480 / img.width, 284 / img.height);
      const [width, height] = [img.width * scale, img.height * scale];
      paint.drawImage(img, (480 - width) / 2, (300 - height) / 2, width, height);
      return canvas.toDataURL("image/webp", 0.85).split(",")[1];
    }, png);
    await page.close();
    const bytes = Buffer.from(webp, "base64");
    await writeFile(new URL(`${key}.webp`, out), bytes);
    console.log(`${key}: ${(bytes.length / 1024).toFixed(1)} kB`);
  };
  while (keys.length) await Promise.all(keys.splice(0, 5).map(shoot));
} finally {
  await browser.close();
  await server.close();
}
