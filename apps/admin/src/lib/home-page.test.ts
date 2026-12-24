import { describe, expect, it } from "vitest";
import { heroForm, heroInput, sameHero } from "./home-page.ts";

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
});
