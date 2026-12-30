import { expect, test } from "vitest";
import { isUsedUp, matches } from "./add-section.ts";
import type { Component } from "./component-form.ts";
import type { SectionKind } from "./section-document.ts";

const banner: Component = {
  key: "banner",
  name: { en: "Banner" },
  category: "banner",
  settings: [],
};

test("the search takes words in any order, without accents or capitals", () => {
  const texts = ["Otázky a odpovědi", "Otázky, které po kliknutí ukážou odpověď", "Text"];
  expect(matches("  ODPOVEDI otazky ", texts)).toBe(true);
  expect(matches("otázky banner", texts)).toBe(false);
  expect(matches("", texts)).toBe(true);
});

test("a section of the platform is used up at its limit, a component never", () => {
  const there: Partial<Record<SectionKind, number>> = { hero: 1, page_text: 1, categories: 1 };
  const used = (kind: SectionKind) => there[kind] ?? 0;
  expect(isUsedUp("hero", used)).toBe(true);
  expect(isUsedUp("page_text", used)).toBe(true);
  expect(isUsedUp("categories", used)).toBe(false);
  expect(isUsedUp("blog", used)).toBe(false);
  expect(isUsedUp(banner, used)).toBe(false);
});
