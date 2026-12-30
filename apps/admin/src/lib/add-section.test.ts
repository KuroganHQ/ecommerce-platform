import { expect, test } from "vitest";
import { isUsedUp, matches } from "./add-section.ts";
import type { Component } from "./component-form.ts";
import { blankSection, componentSection } from "./home-page.ts";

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
  const once = [blankSection("blog"), componentSection(banner), componentSection(banner)];
  expect(isUsedUp("blog", once)).toBe(true);
  expect(isUsedUp("categories", [...once, blankSection("categories")])).toBe(false);
  expect(isUsedUp(banner, once)).toBe(false);
});
