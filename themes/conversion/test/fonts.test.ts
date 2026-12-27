import { readFileSync } from "node:fs";
import { beforeEach, expect, test, vi } from "vitest";
import presets from "../src/theme/presets.json";

beforeEach(() => vi.resetModules());

const heading = async (fonts: Record<string, string>) => {
  vi.doMock("../theme.tokens.json", () => ({ default: { fonts } }));
  return (await import("../src/lib/fonts")).headingFont;
};

test("the font of the headings is loaded early, however its name is quoted", async () => {
  expect(await heading({ display: 'Figtree, "Figtree Fallback"' })).toContain("figtree");
  vi.resetModules();
  expect(await heading({ display: "'Atelier Display', serif" })).toContain("atelier-display");
});

test("a theme without a font of its own for headings has none to load early", async () => {
  expect(await heading({ sans: "Figtree" })).toBeUndefined();
});

test.each(presets)(
  "$key loads its font early and swaps it for one of the same widths",
  async ({ tokens }) => {
    const css = ["fonts", "global"]
      .map((name) => readFileSync(new URL(`../src/styles/${name}.css`, import.meta.url), "utf8"))
      .join("");
    const [font = "", fallback = ""] = tokens.fonts.display.replaceAll('"', "").split(", ");
    expect(await heading({ display: font })).toBeDefined();
    expect(fallback).toBe(`${font} Fallback`);
    expect(css).toMatch(new RegExp(`font-family: "${fallback}";[^}]*size-adjust: [0-9.]+%`));
  },
);
