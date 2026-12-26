import { beforeEach, expect, test, vi } from "vitest";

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
