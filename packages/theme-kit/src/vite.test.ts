import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { expect, test } from "vitest";
import { themeTokens } from "./vite.ts";

const FONTS = `/* Fonts */
@font-face {
  font-family: Bold;
  src: url("../fonts/bold.woff2");
}
@font-face {
  font-family: "Bold Fallback";
  src: local("Arial");
}
@font-face {
  font-family: Other;
  src: url("../fonts/other.woff2");
}
@font-face {
  font-family: "Brand Serif";
  src: url("../fonts/brand.woff2");
}
@font-face {
  font-family: "Shop Sign";
  src: url("../fonts/shop.woff2");
}
`;
const texts = { cs: "x", sk: "x", en: "x" };
const preset = (key: string, sans: string) => ({
  key,
  name: texts,
  audience: texts,
  variants: { header: "bar", home: "shelves" },
  style: {},
  tokens: { colors: {}, fonts: { sans }, radius: {} },
});
const PRESETS = [
  preset("bold", 'Bold, "Bold Fallback", sans-serif'),
  preset("brand", 'Other, "Brand Serif", serif'),
];

async function theme(sans = 'Bold, "Bold Fallback", sans-serif') {
  const root = await mkdtemp(path.join(tmpdir(), "vite-"));
  const files = {
    "src/theme/presets.json": JSON.stringify(PRESETS),
    "src/theme/active.json": JSON.stringify({ variants: { header: "bar", home: "shelves" } }),
    "src/variants/header/bar.astro": "",
    "src/variants/header/centered.astro": "",
    "src/variants/home/panels/hero.astro": "",
    "src/variants/home/shelves/hero.astro": "",
    "theme.tokens.json": JSON.stringify({
      colors: {},
      fonts: { sans },
      radius: {},
    }),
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

test("a font the look does not name leaves no rule behind", async () => {
  const { css } = await theme();
  const out = await css("src/styles/fonts.css", FONTS);
  expect(out).toContain("bold.woff2");
  expect(out).toContain("Bold Fallback");
  expect(out).not.toContain("other.woff2");
  expect(out).not.toContain("brand.woff2");
});

test("a font that no preset names is the shop's own and keeps its rule", async () => {
  const { css } = await theme();
  for (const sheet of ["global", "fonts"])
    expect(await css(`src/styles/${sheet}.css`, FONTS)).toContain("shop.woff2");
});

test("a font named in single quotes keeps its rule", async () => {
  const { css } = await theme("'Bold', 'Bold Fallback'");
  const out = await css("src/styles/fonts.css", FONTS);
  expect(out).toContain("bold.woff2");
  expect(out).toContain("Bold Fallback");
});

test.each([
  ["src/styles/own.css", ".sign { font-family: Other, serif }", "other"],
  ["src/components/Sign.astro", "<p style=\"font-family: 'Other'\">Sign</p>", "other"],
  ["src/islands/Sign.tsx", '<p class="font-[Other]">Sign</p>', "other"],
  ["src/styles/small.css", ".sign { font-family: other, serif }", "other"],
  ["src/components/Brand.astro", "<p class=\"font-['Brand_Serif']\">Sign</p>", "brand"],
])("a font that %s uses keeps its rule, whatever the look names", async (file, text, font) => {
  const { root, css } = await theme();
  await mkdir(path.dirname(path.join(root, file)), { recursive: true });
  await writeFile(path.join(root, file), text);
  for (const sheet of ["global", "fonts"])
    expect(await css(`src/styles/${sheet}.css`, FONTS)).toContain(`${font}.woff2`);
});

test("a comment and the rule itself are no use of a font", async () => {
  const { root, css } = await theme();
  const sheet = `/* Other is here for later */\n${FONTS}`;
  await mkdir(path.join(root, "src/styles"), { recursive: true });
  await writeFile(path.join(root, "src/styles/global.css"), sheet);
  expect(await css("src/styles/global.css", sheet)).not.toContain("other.woff2");
});

test("a theme from before the presets keeps its stylesheet", async () => {
  const { root, css } = await theme();
  await rm(path.join(root, "src/theme"), { recursive: true });
  expect(await css("src/styles/global.css", "a{}")).toMatch(/^a\{\}\n@source not inline/);
});

test("the main stylesheet has the fonts of the look only, and no class for a word of the code", async () => {
  const { css } = await theme();
  const out = await css("src/styles/global.css", `@import "tailwindcss";\n${FONTS}`);
  expect(out).toContain("bold.woff2");
  expect(out).not.toContain("other.woff2");
  expect(out).toContain('@source not inline("filter");');
});
