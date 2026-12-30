#!/usr/bin/env node
// Pictures of the sections for the "Add a section" dialog, taken from the real sections:
//   node scripts/component-pictures.mjs [key ...]
import { mkdir, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { componentPage } from "./lib/component-page.mjs";
import { SAMPLES, SECTIONS, shop } from "./lib/component-samples.mjs";

const require = createRequire(new URL("../e2e/package.json", import.meta.url));
const { chromium } = require("@playwright/test");

const out = new URL("../apps/admin/src/assets/sections/", import.meta.url);
const SIZE = { width: 960, height: 600 };
const sections = [
  ...Object.entries(SECTIONS).map(([type, content]) => ({ id: type, type, ...content })),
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
    await page.addStyleTag({
      content: `main { display: grid; align-content: safe center; height: 600px; overflow: hidden }
        main > section { margin: 0 }`,
    });
    const png = (await page.screenshot()).toString("base64");
    const webp = await page.evaluate(async (data) => {
      const img = new Image();
      img.src = `data:image/png;base64,${data}`;
      await img.decode();
      const canvas = Object.assign(document.createElement("canvas"), { width: 480, height: 300 });
      const paint = canvas.getContext("2d");
      paint.imageSmoothingQuality = "high";
      paint.drawImage(img, 0, 0, 480, 300);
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
process.exit(0);
