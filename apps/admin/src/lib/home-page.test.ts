import { describe, expect, it } from "vitest";
import { ApiError } from "./authed-fetch.ts";
import {
  apart,
  blankSection,
  emptyShows,
  heroForm,
  heroInput,
  liveChanges,
  overtakes,
  refusedPlace,
  sameHero,
  sectionForm,
  sectionInput,
  textProblem,
  together,
  toggleMarket,
} from "./home-page.ts";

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

  it("keeps a picture that is only decoration", () => {
    const hero = { image: { asset_id: "a", alt: {}, decorative: true } };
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

describe("home page sections", () => {
  const story = {
    id: "s-story",
    type: "text_picture" as const,
    heading: { cs: "Dílna" },
    text: { cs: "Šijeme doma." },
    image: { asset_id: "a", alt: { cs: "Šicí stroj" } },
    image_side: "left" as const,
    button: { label: { cs: "O nás" }, href: "/pages/o-nas" },
  };

  it.each([
    story,
    { ...story, image: { asset_id: "a", alt: {}, decorative: true } },
    {
      id: "categories",
      type: "categories" as const,
      layout: "small" as const,
      heading: { cs: "Oddělení" },
      category_ids: ["b", "a"],
    },
    {
      id: "featured",
      type: "products" as const,
      layout: "row" as const,
      source: { kind: "automatic" as const },
      hidden: true,
      markets: ["cz"],
    },
    ...[
      { kind: "first_category" as const },
      { kind: "category" as const, id: "c" },
      { kind: "collection" as const, id: "c" },
      { kind: "picked" as const, product_ids: ["p", "o"] },
    ].map((source) => ({
      id: `s-${source.kind}`,
      type: "products" as const,
      layout: "grid" as const,
      source,
    })),
    { id: "for-you", type: "for_you" as const },
    {
      id: "s-logos",
      type: "component" as const,
      component: "logo-strip",
      settings: { heading: { cs: "Značky" }, later: 5 },
    },
    { id: "home-blog", type: "blog" as const },
  ])("keeps a saved section as it is: $id", (section) => {
    expect(sectionInput(sectionForm(section))).toEqual(section);
  });

  it("sends a new text section without the parts nobody filled in", () => {
    const blank = blankSection("text_picture");
    expect(blank.id).toMatch(/^s-[a-z0-9]{1,62}$/);
    expect(sectionInput({ ...blank, heading: { cs: " Dílna ", sk: " " } })).toEqual({
      id: blank.id,
      type: "text_picture",
      heading: { cs: "Dílna" },
      text: {},
      image_side: "right",
    });
  });

  it("sends a half-filled button, so that the server says what is missing", () => {
    const half = { ...blankSection("text_picture"), href: "/c/tricka" };
    expect(sectionInput(half)).toMatchObject({ button: { label: {}, href: "/c/tricka" } });
  });

  it("does not send the description of a picture that is only decoration", () => {
    const form = { ...sectionForm(story), decorative: true };
    expect(sectionInput(form)).toMatchObject({
      image: { asset_id: "a", alt: {}, decorative: true },
    });
  });

  it.each([
    ["s-a.text.sk", { section: "s-a", field: "text", locale: "sk" }],
    ["s-a.markets", { section: "s-a", field: "markets" }],
    ["s-a.logos.2.image", { section: "s-a", field: "logos.2.image" }],
    [
      "s-a.logos.0.image.alt.pt-BR",
      { section: "s-a", field: "logos.0.image.alt", locale: "pt-BR" },
    ],
    ["s-f", { section: "s-f" }],
  ])("reads where a refusal belongs from %s", (field, place) => {
    expect(refusedPlace(new ApiError(422, "invalid_home", "", field))).toEqual(place);
  });

  it("knows no place without a field", () => {
    expect(refusedPlace(new ApiError(409, "home_draft_changed"))).toBeUndefined();
    expect(refusedPlace(new TypeError("network"))).toBeUndefined();
  });

  it.each([
    ["heading", "x".repeat(61), { key: "homePage.tooLong", max: 60 }],
    ["heading", "👕".repeat(60), { key: "homePage.fillIn", max: 60 }],
    ["text", "a\nb\n\nc\nd\ne", { key: "homePage.tooManyParagraphs", max: 4 }],
    ["text", "", { key: "homePage.fillIn", max: 600 }],
    ["alt", "", { key: "homePage.describe", max: 300 }],
  ])("says what is wrong with %s", (field, text, message) => {
    expect(textProblem(field, text)).toEqual(message);
  });

  it("limits a section to markets, and to none when every market is ticked again", () => {
    const all = ["cz", "sk", "de"];
    expect(toggleMarket([], all, "sk", false)).toEqual(["cz", "de"]);
    expect(toggleMarket(["cz", "de"], all, "sk", true)).toEqual([]);
    expect(toggleMarket(["cz", "gone"], all, "de", true)).toEqual(["cz", "de"]);
  });
});

describe("the sections of a content page", () => {
  const text = { id: "page-text", type: "page_text" as const, blocks: { cs: [] } };

  it("have a hero only when it is the first one", () => {
    const list = [{ id: "hero", type: "hero" as const, title: { cs: "Zima" } }, text];
    expect(apart(list)).toEqual({ hero: { title: { cs: "Zima" } }, sections: [text] });
    expect(together(apart(list))).toEqual(list);
    expect(together(apart([text]))).toEqual([text]);
  });

  it("send the text without blocks that nobody has filled in", () => {
    const form = sectionForm(text);
    form.blocks = {
      cs: [
        { type: "heading", text: "", level: 3 },
        { type: "heading", text: "Kdo jsme", level: 2 },
        { type: "button", label: "Dál", href: "" },
      ],
    };
    expect(sectionInput(form)).toEqual({ ...text, blocks: { cs: form.blocks.cs?.slice(1) } });
  });
});

describe("what happened to the live page since a draft was made", () => {
  const waits = { live: "v1", draft: "d", status: "published" as const };
  const from = { ...waits, published_at: "2999-01-01T08:00:00Z" };

  it("is nothing while only the draft is saved again", () => {
    expect(liveChanges(from, { ...from, draft: "d2" })).toEqual([]);
    expect(liveChanges({ live: "v1" }, { live: "v1", status: null, published_at: null })).toEqual(
      [],
    );
  });

  it("names newer content and where the page is now", () => {
    expect(liveChanges(from, { ...from, live: "v2" })).toEqual(["content"]);
    expect(liveChanges(from, { ...from, published_at: "2998-01-01T08:00:00Z" })).toEqual([
      "scheduled",
    ]);
    expect(liveChanges(from, { ...from, published_at: "2026-01-01T08:00:00Z" })).toEqual([
      "published",
    ]);
    expect(liveChanges(from, { ...from, live: "v2", status: "draft" })).toEqual([
      "content",
      "draft",
    ]);
  });

  it("overtakes an editor only with another draft, or a live page where there is no draft", () => {
    expect(overtakes({ ...from, live: "v2", status: "draft" }, from)).toBe(false);
    expect(overtakes({ ...from, draft: "d2" }, from)).toBe(true);
    const [now, mine] = [{ live: "v2", draft: null }, { live: "v1" }];
    expect(overtakes(now, mine)).toBe(true);
    expect(overtakes({ ...now, status: "draft" }, { ...now, status: "published" })).toBe(false);
  });
});
