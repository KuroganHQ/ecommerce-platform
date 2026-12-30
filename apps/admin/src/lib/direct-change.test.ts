import { describe, expect, it } from "vitest";
import {
  alsoShownIn,
  type DirectChange,
  type HomeText,
  lookOf,
  madeForNow,
  shownTexts,
  textNow,
} from "./direct-change.ts";
import type { Home } from "./home-page.ts";

const home: Home = {
  revision: { live: "v0", draft: "d" },
  current: { live: "v1", draft: "d" },
  hero: { subtitle: { cs: "Trička", sk: "Tričká" } },
  sections: [
    { id: "featured", type: "products", layout: "row", source: { kind: "automatic" } },
    {
      id: "s-1",
      type: "text_picture",
      heading: { cs: "O nás", sk: "O nás" },
      text: { cs: "Šijeme.", sk: "Šijeme." },
      button: { label: { cs: "Více", sk: "Viac" }, href: "/pages/o-nas" },
    },
  ],
  components: [],
  supported_sections: ["hero", "products", "text_picture"],
  missing_translations: [],
  empty_sections: [],
  standard: {
    title: { cs: "Nové kousky", sk: "Nové kúsky" },
    subtitle: { cs: "Shop", sk: "Shop" },
    cta: { cs: "Nakupovat", sk: "Nakupovať" },
  },
};
const text = (section: string, part: HomeText["part"], locale: string, said: string): HomeText => ({
  section,
  part,
  locale,
  text: said,
});

describe("a change without the large model", () => {
  const change: DirectChange = {
    made_for: { theme: "t1", look: null, home: "v1" },
    tokens: { colors: { buy: "#17703e" }, radius: { md: "0" } },
    texts: [],
  };

  it("names its values like the look form", () => {
    expect(lookOf(change)).toEqual({ "colors.buy": "#17703e", "radius.md": "0" });
  });

  it("belongs to the theme, look and home page it was made for", () => {
    const look = { revision_id: "t1", tokens: {}, fonts: [], contrast: [] };
    expect(madeForNow(change, look, home)).toBe(true);
    expect(madeForNow(change, { ...look, revision_id: "t2" }, home)).toBe(false);
    expect(madeForNow(change, { ...look, version: "l1" }, home)).toBe(false);
    const published = { ...home, current: { live: "v2", draft: null } };
    expect(madeForNow(change, look, published)).toBe(false);
    const drafted = { ...home, current: { live: "v1", draft: "d" } };
    expect(madeForNow(change, look, drafted)).toBe(true);
  });

  it("says what stands there now and which languages show the new text too", () => {
    expect(textNow(home, text("hero", "heading", "sk", "x"))).toBe("Nové kúsky");
    expect(textNow(home, text("featured", "heading", "sk", "x"))).toBeUndefined();
    expect(alsoShownIn(home, text("hero", "heading", "sk", "x"))).toEqual([]);
    expect(alsoShownIn(home, text("featured", "heading", "sk", "x"))).toEqual(["cs"]);
  });

  it("reaches the preview at the places it knows", () => {
    expect(shownTexts([text("hero", "button", "sk", "Kúpiť")])).toEqual([
      { id: "hero", part: "button", text: "Kúpiť", locale: "sk", changed: true },
    ]);
  });
});
