import type { Component } from "./component-form.ts";
import { MOST } from "./home-page.ts";
import type { SectionKind } from "./section-document.ts";

export type Addable = SectionKind | Component;
export type Category = Component["category"];

export const CATEGORIES: readonly Category[] = [
  "banner",
  "text",
  "media",
  "products",
  "trust",
  "contact",
  "other",
];

const BUILT_IN: Record<SectionKind, Category> = {
  hero: "banner",
  page_text: "text",
  categories: "products",
  products: "products",
  for_you: "products",
  blog: "text",
  text_picture: "text",
};

export const keyOf = (item: Addable) => (typeof item === "string" ? item : item.key);
export const categoryOf = (item: Addable): Category =>
  typeof item === "string" ? BUILT_IN[item] : item.category;

export const mostOf = (kind: SectionKind) => (kind === "hero" ? 1 : MOST[kind]);
export const isUsedUp = (item: Addable, used: (kind: SectionKind) => number) =>
  typeof item === "string" && used(item) >= mostOf(item);

const fold = (text: string) => text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

export const matches = (search: string, texts: readonly string[]) => {
  const all = fold(texts.join(" "));
  return fold(search)
    .split(/\s+/)
    .every((word) => all.includes(word));
};
