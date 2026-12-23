import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { cs } from "../i18n/cs.ts";
import { en } from "../i18n/en.ts";
import { sk } from "../i18n/sk.ts";
import { replyBlocks, suggestionsFor } from "./assistant.ts";
import { locate, sections } from "./nav.ts";

const apiPages = new Map(
  [
    ...readFileSync(
      new URL("../../../../crates/commerce/src/ai/chat/pages.rs", import.meta.url),
      "utf8",
    ).matchAll(/^ {4}\w+ "([a-z_]+)" "(\/[^"]*)" /gm),
  ].map(([, key, path]) => [path, key]),
);

describe("the page the assistant is told about", () => {
  it("is the API's key for every page of the menu", () => {
    const pages = sections.flatMap((s) => s.pages);
    const unknown = pages.filter((p) => p.chatPage === null).map((p) => p.href);
    expect(unknown).toEqual(["/platform/jobs"]);
    expect(
      Object.fromEntries(pages.filter((p) => p.chatPage).map((p) => [p.href, p.chatPage])),
    ).toEqual(Object.fromEntries(apiPages));
  });

  it("covers detail pages and leaves out pages the API does not know", () => {
    expect(locate("/products/42").page?.chatPage).toBe("products");
    expect(locate("/content/blog/42").page?.chatPage).toBe("blog");
    expect(locate("/settings").page?.chatPage).toBeNull();
    expect(locate("/account/security").page).toBeUndefined();
  });
});

describe("a reply as paragraphs and lists", () => {
  it("makes every line a paragraph and joins neighbouring items into one list", () => {
    expect(
      replyBlocks("Two orders wait.\n\n- 100165\n- 100166\nShip them today.\n- one more"),
    ).toEqual([
      { kind: "paragraph", text: "Two orders wait." },
      { kind: "list", items: ["100165", "100166"] },
      { kind: "paragraph", text: "Ship them today." },
      { kind: "list", items: ["one more"] },
    ]);
  });

  it("keeps markup, minus signs and dashes inside a line as text", () => {
    expect(replyBlocks("<b>5</b> - 3 = 2\n-5 % in SK\r\n  - indented item  ")).toEqual([
      { kind: "paragraph", text: "<b>5</b> - 3 = 2" },
      { kind: "paragraph", text: "-5 % in SK" },
      { kind: "list", items: ["indented item"] },
    ]);
    expect(replyBlocks(" \n ")).toEqual([]);
  });
});

describe("suggested requests", () => {
  const texts = (page: Parameters<typeof suggestionsFor>[0], record: boolean) =>
    suggestionsFor(page, record).map((key) => en.assistant.suggest[key]);

  it("fit the open record", () => {
    expect(texts("products", true)).toEqual([
      "Write a better description for this product",
      "Write the SEO title and meta description for this product",
      "Translate this product into Slovak",
    ]);
    expect(texts("content_pages", true)).toEqual([
      "Write the SEO title and meta description for this page",
      "Translate this page into Slovak",
    ]);
    expect(texts("menus", true)).toEqual(["Translate this menu into Slovak"]);
  });

  it("offer changes of many products on lists of products and prices", () => {
    expect(texts("products", false)[0]).toBe("Raise all prices by 5 %");
    expect(texts("price_lists", false)[0]).toBe("Raise all prices by 5 %");
  });

  it("are the general questions on every other page, or outside the menu", () => {
    const general = [
      "Which orders should I ship first?",
      "How were sales in the last 30 days?",
      "What should I fix in the shop first?",
    ];
    expect(texts("webhooks", false)).toEqual(general);
    expect(texts(undefined, false)).toEqual(general);
  });

  it("exist in every language", () => {
    for (const d of [cs, sk])
      expect(Object.keys(d.assistant.suggest)).toEqual(Object.keys(en.assistant.suggest));
  });
});
