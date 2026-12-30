import { describe, expect, it } from "vitest";
import {
  allLanguages,
  changedTexts,
  sameTexts,
  type Translation,
  withoutTitle,
  withTyped,
} from "./page-texts.ts";

const text = (locale: string, title: string, slug = ""): Translation => ({
  locale,
  title,
  slug,
  blocks: [],
});

describe("the title and address of a page that two people change", () => {
  const before = [text("cs", "O nás", "o-nas"), text("sk", "O nás")];

  it("are written over what is stored now only where somebody typed", () => {
    const typed = [text("cs", "Kdo jsme", "o-nas"), text("sk", "O nás")];
    const now = [
      { ...text("cs", "O nás", "o-firme"), blocks: [{ type: "rich_text" as const, html: "a" }] },
      text("sk", "Kto sme"),
    ];
    expect(withTyped(typed, before, now)).toEqual([
      { ...text("cs", "Kdo jsme", "o-firme"), blocks: [{ type: "rich_text", html: "a" }] },
      text("sk", "Kto sme"),
    ]);
  });

  it("are sent without anything nobody typed", () => {
    const typed = [{ ...text("cs", "Kdo jsme", "o-nas"), seo_title: "Dílna" }, text("sk", "O nás")];
    expect(changedTexts(typed, before)).toEqual([
      { locale: "cs", title: "Kdo jsme", seo_title: "Dílna" },
    ]);
    expect(changedTexts(before, before)).toEqual([]);
  });

  it("need a title in every language that has something", () => {
    const nothing = text("sk", "");
    const untitled = { ...text("sk", ""), slug: "kto-sme" };
    expect(withoutTitle([text("cs", "O nás"), nothing], "cs")).toBeUndefined();
    expect(withoutTitle([text("cs", "O nás"), untitled], "cs")).toBe(untitled);
    expect(withoutTitle([text("cs", ""), nothing], "sk"), "at least one").toBe(nothing);
  });

  it("can be emptied", () => {
    const typed = [text("cs", "O nás", "o-nas"), text("sk", "")];
    expect(withTyped(typed, before, before)[1]?.title).toBe("");
  });

  it("count as the same whether an empty field is missing or empty", () => {
    expect(
      sameTexts(before, [{ ...text("cs", "O nás", "o-nas"), excerpt: "" }, text("sk", "O nás")]),
    ).toBe(true);
    expect(sameTexts(before, [text("cs", "O nás", "o-nas"), text("sk", "Kto sme")])).toBe(false);
    expect(allLanguages({ translations: before }).map((tr) => tr.locale)).toEqual([
      "cs",
      "sk",
      "en",
    ]);
  });
});
