import { describe, expect, it } from "vitest";
import {
  alsoShownIn,
  directChange,
  type HomeText,
  isEmpty,
  shownTexts,
  textNow,
  together,
  withTexts,
} from "./direct-change.ts";
import { type Home, heroInput, sectionInput } from "./home-page.ts";

const home: Home = {
  revision: { live: "v1", draft: null },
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
  it("is read from the answer", () => {
    const texts = [text("hero", "heading", "sk", "Leto")];
    const change = directChange({
      answer: "changes",
      tokens: { colors: { buy: "#17703e" }, radius: { md: "0" } },
      texts,
    });
    expect(change).toEqual({ look: { "colors.buy": "#17703e", "radius.md": "0" }, texts });
    expect(isEmpty(change)).toBe(false);
    expect(isEmpty({ look: {}, texts: [] })).toBe(true);
  });

  it("joins the next wish, whose value wins", () => {
    const first = {
      look: { "colors.buy": "#17703e", "radius.md": "0" },
      texts: [text("hero", "heading", "sk", "Leto"), text("hero", "text", "sk", "Zľavy")],
    };
    const next = {
      look: { "colors.buy": "#111111" },
      texts: [text("hero", "heading", "sk", "Jeseň")],
    };
    expect(together(first, next)).toEqual({
      look: { "colors.buy": "#111111", "radius.md": "0" },
      texts: [text("hero", "text", "sk", "Zľavy"), text("hero", "heading", "sk", "Jeseň")],
    });
  });

  it("puts a text on its place and leaves the rest of the page alone", () => {
    const page = withTexts(home, [
      text("hero", "heading", "sk", "Leto je tu"),
      text("s-1", "button", "cs", "Číst dál"),
      text("s-1", "text", "sk", "Šijeme v Žiline."),
    ]);
    expect(heroInput(page.hero)).toEqual({
      title: { cs: "Nové kousky", sk: "Leto je tu" },
      subtitle: { cs: "Trička", sk: "Tričká" },
    });
    const [featured, story] = page.sections.map(sectionInput);
    expect(featured).toEqual(home.sections[0]);
    expect(story).toMatchObject({
      heading: { cs: "O nás", sk: "O nás" },
      text: { cs: "Šijeme.", sk: "Šijeme v Žiline." },
      button: { label: { cs: "Číst dál", sk: "Viac" }, href: "/pages/o-nas" },
    });
  });

  it("starts from the live page, not from an unpublished draft", () => {
    const draft = {
      id: "d",
      live_changed: false,
      hero: { cta: { sk: "Rozrobené" } },
      sections: [],
    };
    const page = withTexts({ ...home, draft }, [text("hero", "heading", "sk", "Leto")]);
    expect(page.hero.cta).toEqual({});
    expect(page.sections).toHaveLength(2);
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
