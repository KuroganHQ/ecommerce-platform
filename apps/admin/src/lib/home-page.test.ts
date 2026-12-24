import { describe, expect, it } from "vitest";
import { emptyShows, heroForm, heroInput, sameHero } from "./home-page.ts";

describe("home hero form", () => {
  it("sends only what the merchant wrote", () => {
    const form = heroForm({});
    form.title = { cs: "  Zima ", sk: "" };
    form.cta = { cs: " " };
    form.alt = { cs: "a description without a picture" };
    expect(heroInput(form)).toEqual({ title: { cs: "Zima" } });
  });

  it("keeps a saved hero as it is", () => {
    const hero = {
      title: { cs: "Zima", en: "Winter" },
      image: { asset_id: "a", alt: { cs: "Bunda" } },
    };
    expect(heroInput(heroForm(hero))).toEqual(hero);
  });

  it("knows the same hero whatever the order of its languages", () => {
    const typed = heroForm({ title: { sk: "Zima", cs: "Zima" }, cta: { cs: " " } });
    expect(sameHero(typed, heroForm({ title: { cs: "Zima", sk: "Zima" } }))).toBe(true);
    expect(sameHero(typed, heroForm({ title: { cs: "Zima", sk: "Leto" } }))).toBe(false);
  });

  it.each([
    ["no language has a text", {}, "standard"],
    ["only this one has a text", { sk: "Zima" }, "standard"],
    ["the others hold blanks", { cs: " " }, "standard"],
    ["another language has a text and this one has none", { cs: "Zima", sk: "" }, "other"],
    ["this one and another have a text", { cs: "Zima", sk: "Zima" }, undefined],
  ])("says what an empty Slovak field shows when %s", (_, texts, shown) => {
    expect(emptyShows(texts, "sk")).toBe(shown);
  });
});
