import { describe, expect, it } from "vitest";
import type { Schemas } from "./api.ts";
import type { MenuEntry } from "./content-form.ts";
import { entryAt, pageAt, readPlace } from "./preview-place.ts";

const page = (id: string, slug: Record<string, string>, kind = "page") =>
  ({ id, kind, slug, title: slug, status: "published" }) as Schemas["PageSummary"];
const at = (slug: string, locale: string) =>
  ({ kind: "page", slug, locale, marketLocale: "cs" }) as const;

describe("the page behind an address", () => {
  const pages = [
    page("about", { cs: "o-nas", en: "about" }),
    page("contact", { cs: "kontakt" }),
    page("contact-sk", { sk: "kontakt" }),
    page("post", { cs: "novinky" }, "blog_post"),
  ];

  it("is the one with this address in the language shown, else in the market's own", () => {
    expect(pageAt(pages, at("about", "en"))).toMatchObject({ id: "about", shownLocale: "en" });
    expect(pageAt(pages, at("kontakt", "sk"))).toMatchObject({
      id: "contact-sk",
      shownLocale: "sk",
    });
    expect(pageAt(pages, at("kontakt", "en"))).toMatchObject({ id: "contact", shownLocale: "cs" });
  });

  it("opens the text the shop shows, not the one the address is in", () => {
    expect(pageAt(pages, at("o-nas", "en"))).toMatchObject({ id: "about", shownLocale: "en" });
    expect(pageAt(pages, at("about", "sk"))).toMatchObject({ id: "about", shownLocale: "cs" });
  });

  it("is one that shoppers see", () => {
    const hidden = { ...page("draft", { sk: "kontakt" }), status: "draft" } as const;
    const later = { ...page("later", { sk: "kontakt" }), published_at: "2999-01-01T00:00:00Z" };
    const seen = page("contact", { cs: "kontakt" });
    expect(pageAt([hidden, later, seen], at("kontakt", "sk"))?.id).toBe("contact");
  });

  it("is none when nothing or something else has the address", () => {
    expect(pageAt(pages, at("obchod", "cs"))).toBeUndefined();
    expect(pageAt(pages, at("novinky", "cs"))).toBeUndefined();
    const twice = [page("a", { sk: "akce" }), page("b", { en: "akce" })];
    expect(pageAt(twice, { ...at("akce", "de"), marketLocale: "cs" })).toBeUndefined();
  });
});

describe("a clicked menu entry", () => {
  const entry = (name: string, children: MenuEntry[] = []): MenuEntry => ({
    link: { type: "url", url: "/" },
    label_i18n: { cs: name },
    children,
  });
  const items = [entry("Trika", [entry("Nové"), entry("Vše")]), entry("O  nás")];
  const at = (path: number[], of: number[], words: string) =>
    entryAt(items, { kind: "menu", menu: "main", at: path, of, words }, (e) => e.label_i18n?.cs);

  it("is known by its place and its words, with as many entries as the shop shows", () => {
    expect(at([1], [2], "O nás")).toEqual([1]);
    expect(at([0, 1], [2, 2], "Vše")).toEqual([0, 1]);
    expect(at([0], [2], "O nás")).toBeUndefined();
    expect(at([0, 0], [2, 2], "Vše")).toBeUndefined();
    expect(at([0], [1], "Trika")).toBeUndefined();
    expect(at([0, 1], [2, 3], "Vše")).toBeUndefined();
    expect(at([5], [2], "Trika")).toBeUndefined();
    expect(entryAt(items, { kind: "menu", menu: "main" }, () => undefined)).toBeUndefined();
  });
});

describe("a message from the frame", () => {
  it("names the section of a content page", () => {
    const sent = { kind: "page", slug: "o-nas", section: "s-1", at: "heading", block: 2, of: 3 };
    expect(readPlace(sent)).toEqual(sent);
    expect(readPlace({ ...sent, section: 1, at: "x" })).toEqual({
      kind: "page",
      slug: "o-nas",
      block: 2,
      of: 3,
    });
  });

  it("keeps only what a place can have", () => {
    expect(readPlace({ kind: "page", slug: "../orders", part: "x", block: "1", of: 2 })).toEqual({
      kind: "page",
    });
    expect(readPlace({ kind: "menu", menu: "x", at: ["0"], of: [1], html: "<b>" })).toEqual({
      kind: "menu",
      menu: "main",
    });
    expect(readPlace({ kind: "post", slug: "mikiny", block: 1, of: 3 })).toEqual({
      kind: "post",
      slug: "mikiny",
      block: 1,
      of: 3,
    });
  });
});
