import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { expect, test } from "vitest";
import { themeTokens } from "./vite.ts";

async function theme() {
  const root = await mkdtemp(path.join(tmpdir(), "vite-"));
  const files = {
    "src/theme/presets.json": "[]",
    "src/theme/active.json": JSON.stringify({ variants: { header: "bar", home: "shelves" } }),
    "src/variants/header/bar.astro": "",
    "src/variants/header/centered.astro": "",
    "src/variants/home/panels/hero.astro": "",
    "src/variants/home/shelves/hero.astro": "",
  };
  for (const [file, text] of Object.entries(files)) {
    await mkdir(path.dirname(path.join(root, file)), { recursive: true });
    await writeFile(path.join(root, file), text);
  }
  const plugin = themeTokens();
  plugin.configResolved({ root });
  const css = (file: string, code: string) => plugin.transform.handler(code, path.join(root, file));
  return { root, css };
}

test("the stylesheet is made from the variants of the chosen preset only", async () => {
  const { css } = await theme();
  const out = await css("src/styles/global.css", '@import "tailwindcss";');
  expect(out).toContain('@import "tailwindcss";');
  expect(out?.match(/@source not "[^"]+"/g)).toEqual([
    '@source not "../variants/header/centered.astro"',
    '@source not "../variants/home/panels"',
  ]);
  expect(await css("src/styles/other.css", "a{}")).toBeUndefined();
});

test("a theme from before the presets keeps its stylesheet", async () => {
  const { root, css } = await theme();
  await rm(path.join(root, "src/theme"), { recursive: true });
  expect(await css("src/styles/global.css", "a{}")).toBe("a{}");
});
