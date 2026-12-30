import { describe, expect, it } from "vitest";
import {
  addWords,
  type Block,
  blankBlock,
  blockSentAs,
  changeTable,
  inState,
  isBlankBlock,
  lacksLegalPage,
  legalInput,
  legalPageOf,
  menuFromCategories,
  missingLabel,
  moveItem,
  pageInput,
  pageShopUrl,
  pageState,
  publishable,
  removeItem,
  saveEffect,
  searchState,
  slugify,
  synonymProblem,
  updateMenu,
  validContentHref,
} from "./content-form.ts";

describe("content forms", () => {
  it("strips response-only fields before replacing a page or legal entity", () => {
    const page = {
      id: "id",
      created_at: "now",
      updated_at: "now",
      legal_template_version: "2026-10-16",
      kind: "legal" as const,
      legal_type: "cookies" as const,
      status: "published" as const,
      translations: [{ locale: "cs", title: "Cookies", slug: "cookies", blocks: [] }],
    };
    expect(Object.keys(pageInput(page)).sort()).toEqual([
      "image_asset_id",
      "kind",
      "legal_type",
      "published_at",
      "status",
      "still_covers_experiments",
      "translations",
    ]);
    expect(pageInput(page).still_covers_experiments).toBe(false);
    expect(pageInput({ ...page, still_covers_experiments: true }).still_covers_experiments).toBe(
      true,
    );
    expect(pageInput(page).translations).toEqual(page.translations);
    const entity = {
      company_name: "Shop",
      company_id: "1",
      street: "Street",
      city: "City",
      postal_code: "123",
      country: "cz",
      email: "a@b.cz",
      phone: "",
      registry: "",
      returns_address: "",
      updated_at: "now",
    };
    expect(legalInput(entity)).not.toHaveProperty("updated_at");
    expect(legalInput(entity).country).toBe("CZ");
  });
  it("keeps incomplete translations with entered SEO or excerpt for server validation", () => {
    expect(
      pageInput({
        kind: "page",
        translations: [{ locale: "cs", title: "", slug: "", excerpt: "Entered text" }],
      }).translations,
    ).toHaveLength(1);
  });
  it("limits links to shop paths and supported protocols", () => {
    for (const href of [
      "/pages/doprava",
      "https://shop.example/a",
      "mailto:shop@example.test",
      "tel:+420123456789",
    ])
      expect(validContentHref(href)).toBe(true);
    for (const href of [
      "//evil.example",
      "javascript:alert(1)",
      "http://example.test",
      "/\\evil",
      "/bad\npath",
    ])
      expect(validContentHref(href)).toBe(false);
  });
  it("derives shop slugs", () => {
    expect(slugify(" Příliš žluťoučký / kůň ")).toBe("prilis-zlutoucky-kun");
  });
  it("reorders and removes blocks immutably with bounds", () => {
    const blocks = [blankBlock("heading"), blankBlock("faq")];
    expect(moveItem(blocks, 0, 1)).toEqual([blocks[1], blocks[0]]);
    expect(moveItem(blocks, 0, -1)).toEqual(blocks);
    expect(removeItem(blocks, 1)).toEqual([blocks[0]]);
    expect(blocks).toHaveLength(2);
  });
  it("creates independent block defaults", () => {
    const a = blankBlock("faq"),
      b = blankBlock("faq");
    expect(a).not.toBe(b);
    expect(blankBlock("heading")).toEqual({ type: "heading", text: "", level: 2 });
  });
  it("keeps every row of a table as long as its header", () => {
    const table = blankBlock("table");
    if (table.type !== "table") throw new Error("not a table");
    expect(table).toMatchObject({ columns: ["", ""], rows: [["", ""]] });
    const filled = { ...table, columns: ["Velikost", "Pas"], rows: [["S", "70"]] };
    const wider = changeTable(filled, { addColumn: true });
    expect(wider.columns).toEqual(["Velikost", "Pas", ""]);
    expect(wider.rows).toEqual([["S", "70", ""]]);
    const longer = changeTable(wider, { addRow: true });
    expect(longer.rows).toEqual([
      ["S", "70", ""],
      ["", "", ""],
    ]);
    const typed = changeTable(longer, { row: 1, column: 0, text: "M" });
    expect(typed.rows[1]).toEqual(["M", "", ""]);
    expect(changeTable(typed, { row: "header", column: 2, text: "Boky" }).columns[2]).toBe("Boky");
    expect(changeTable(typed, { removeColumn: 1 })).toMatchObject({
      columns: ["Velikost", ""],
      rows: [
        ["S", ""],
        ["M", ""],
      ],
    });
    expect(changeTable(typed, { removeRow: 0 }).rows).toEqual([["M", "", ""]]);
    expect(filled.rows).toEqual([["S", "70"]]);
  });
  it("adds typed words to a synonym group, split at commas and without repeats", () => {
    expect(addWords(["boty"], " obuv, Boty,, tenisky ")).toEqual(["boty", "obuv", "tenisky"]);
    expect(addWords([], "  ")).toEqual([]);
  });
  it("matches the server's limits for synonym groups", () => {
    expect(synonymProblem(["boty", "obuv"])).toBeUndefined();
    expect(synonymProblem(["boty"])).toBe("tooFew");
    expect(synonymProblem([])).toBe("tooFew");
    expect(synonymProblem(Array.from({ length: 21 }, (_, i) => `${i}`))).toBe("tooMany");
    expect(synonymProblem(["x".repeat(51), "b"])).toBe("tooLong");
    expect(synonymProblem(["\u{1F600}".repeat(50), "b"])).toBeUndefined();
  });
  it("starts a menu from the two top levels of the category tree", () => {
    const node = (id: string, children: { id: string; children: [] }[] = []) => ({ id, children });
    expect(menuFromCategories([node("a", [{ id: "b", children: [] }]), node("c")])).toEqual([
      {
        link: { type: "category", id: "a" },
        label_i18n: {},
        children: [{ link: { type: "category", id: "b" }, label_i18n: {}, children: [] }],
      },
      { link: { type: "category", id: "c" }, label_i18n: {}, children: [] },
    ]);
  });
  it("tells a scheduled page from a published one by its date", () => {
    const now = new Date("2026-12-23T12:00:00Z");
    const later = "2026-12-24T12:00:00Z";
    const earlier = "2026-12-22T12:00:00Z";
    expect(pageState({ status: "draft", published_at: later }, now)).toBe("draft");
    expect(pageState({ status: "published", published_at: later }, now)).toBe("scheduled");
    expect(pageState({ status: "published", published_at: earlier }, now)).toBe("published");
    expect(pageState({ status: "published" }, now)).toBe("published");
  });
  it("publishes a scheduled page now, and schedules for the next morning", () => {
    const now = new Date("2026-12-23T12:00:00Z");
    const later = "2026-12-24T12:00:00Z";
    const earlier = "2026-12-22T12:00:00Z";
    expect(inState({ status: "published", published_at: later }, "published", now)).toEqual({
      status: "published",
      published_at: now.toISOString(),
    });
    expect(inState({ status: "draft", published_at: earlier }, "published", now)).toEqual({
      status: "published",
      published_at: earlier,
    });
    expect(inState({ status: "draft", published_at: null }, "published", now)).toEqual({
      status: "published",
      published_at: null,
    });
    expect(inState({ status: "draft", published_at: later }, "scheduled", now)).toEqual({
      status: "published",
      published_at: later,
    });
    const scheduled = inState({ status: "published", published_at: earlier }, "scheduled", now);
    expect(pageState(scheduled, now)).toBe("scheduled");
    expect(new Date(scheduled.published_at ?? "").getHours()).toBe(9);
    expect(inState({ status: "published", published_at: earlier }, "draft", now)).toEqual({
      status: "draft",
      published_at: earlier,
    });
  });
  it("updates menu children without changing siblings", () => {
    const child = { link: { type: "url" as const, url: "/a" }, children: [] };
    const tree = [{ ...child, children: [child] }, child];
    const next = updateMenu(tree, [0, 0], (e) => ({ ...e, link: { type: "url", url: "/b" } }));
    expect(next[0]?.children?.[0]?.link).toEqual({ type: "url", url: "/b" });
    expect(tree[0]?.children?.[0]?.link).toEqual({ type: "url", url: "/a" });
  });
  it("maps legal field and type labels and preserves product names", () => {
    const labels = { terms: "Terms", company_name: "Company name" };
    const say = (value: string) => missingLabel(value, labels, () => "Czech", "not finished");
    expect(say("terms:cs")).toBe("Terms (Czech)");
    expect(say("terms:cs (unfinished)")).toBe("Terms (Czech): not finished");
    expect(say("company_name")).toBe("Company name");
    expect(say("Blue shirt")).toBe("Blue shirt");
  });
  it("offers new drafts only for a kind of legal page the shop does not have at all", () => {
    const pages = [{ legal_type: "terms" as const }, { legal_type: null }];
    expect(lacksLegalPage(["terms:cs", "cookies:cs"], pages)).toBe(true);
    expect(lacksLegalPage(["terms:sk"], pages), "a translation is missing").toBe(false);
    expect(lacksLegalPage(["terms:cs (unfinished)"], pages)).toBe(false);
    expect(lacksLegalPage([], [])).toBe(false);
  });
  it("opens the page behind a missing legal text, published or not", () => {
    const pages = [
      { id: "about", legal_type: null },
      { id: "p1", legal_type: "terms" as const },
    ];
    expect(legalPageOf("terms:cs", pages)?.id).toBe("p1");
    expect(legalPageOf("terms:cs (unfinished)", pages)?.id).toBe("p1");
    expect(legalPageOf("cookies:cs", pages)).toBeUndefined();
    expect(legalPageOf("company_name", pages)).toBeUndefined();
  });
});

describe("blocks that are not filled in", () => {
  it("are left out, so the server counts the others from the start", () => {
    const blocks = [...(["image", "faq", "table"] as const).map(blankBlock), blankBlock("heading")];
    expect(blocks.map((_, i) => blockSentAs(blocks, i))).toEqual([-1, -1, -1, -1]);
    const mixed = [blankBlock("image"), { type: "rich_text" as const, html: "<p>Ano</p>" }];
    expect(blockSentAs(mixed, 0)).toBe(1);
  });

  it("are never ones with a picture, a table or anything else to see", () => {
    const picture = '<p><img src="/dilna.jpg" alt="Dílna"></p>';
    const seen: Block[] = [
      { type: "rich_text", html: picture },
      { type: "rich_text", html: "<table><tbody><tr><td></td></tr></tbody></table>" },
      { type: "rich_text", html: "<hr>" },
      { type: "faq", items: [{ question: "", answer_html: picture }] },
      { type: "image", asset_id: "a", alt: "", caption: "" },
      { type: "product_grid", title: "", product_ids: ["p"] },
    ];
    expect(seen.filter(isBlankBlock)).toEqual([]);
  });

  it("are never ones that the server has stored", () => {
    const stored: Block[] = [
      { type: "rich_text", html: "" },
      { type: "rich_text", html: "<p></p>" },
    ];
    expect(stored.filter(isBlankBlock)).toEqual([]);
  });
});

describe("the address of a page in the shop", () => {
  const markets = {
    shop_url: "https://shop.example",
    items: [
      { is_default: false, default_locale: "sk" },
      { is_default: true, default_locale: "cs" },
    ],
  };
  const page = (slug: Record<string, string>) => ({
    kind: "page" as const,
    status: "published" as const,
    published_at: "2026-01-01T00:00:00Z",
    slug,
  });

  it("uses the text in the language of the shop", () => {
    expect(pageShopUrl(page({ sk: "o-nas-sk", cs: "o-nas" }), markets)).toBe(
      "https://shop.example/pages/o-nas",
    );
  });

  it("is missing when the page is not written in that language", () => {
    expect(pageShopUrl(page({ sk: "o-nas-sk" }), markets)).toBeUndefined();
  });
});

describe("what saving a page does", () => {
  it("names the effect on the shop", () => {
    expect(saveEffect(undefined, "draft")).toBe("saveDraft");
    expect(saveEffect("draft", "published")).toBe("publishNow");
    expect(saveEffect("published", "published")).toBe("updateLive");
    expect(saveEffect("published", "draft")).toBe("takeDown");
    expect(saveEffect("scheduled", "scheduled")).toBe("publishLater");
  });
});

describe("a search without results", () => {
  it("is new until a group has it, and used only once that group is saved", () => {
    expect(searchState("Kafáč", [["hrnek"]], [])).toBe("new");
    expect(searchState("Kafáč", [["hrnek", "kafáč"]], [["hrnek", "šálek"]])).toBe("unsaved");
    expect(searchState("kafáč", [["hrnek", "kafáč"]], [["hrnek", "kafáč"]])).toBe("saved");
    expect(searchState("kafáč", [], [["hrnek", "kafáč"]])).toBe("new");
  });
});

describe("publishing a page now", () => {
  const now = new Date("2026-03-03T10:00:00Z");
  const page = (published_at: string | null) => ({ status: "published" as const, published_at });

  it("sends the present time when there is no date", () => {
    expect(publishable(page(null), "draft", now).published_at).toBe("2026-03-03T10:00:00.000Z");
    expect(publishable(page(null), "scheduled", now).published_at).toBe("2026-03-03T10:00:00.000Z");
  });

  it("leaves the time of a page nobody saved yet to the server", () => {
    expect(publishable(page(null), undefined, now).published_at).toBeNull();
  });

  it("leaves a chosen date and a page that is already public alone", () => {
    const dated = page("2026-01-01T00:00:00Z");
    expect(publishable(dated, "draft", now)).toBe(dated);
    expect(publishable(page(null), "published", now).published_at).toBeNull();
    const draft = { status: "draft" as const, published_at: null };
    expect(publishable(draft, "draft", now)).toBe(draft);
  });
});
