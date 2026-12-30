import type { Component } from "./component-form.ts";
import { type BuiltInType, MOST, type SectionForm } from "./home-page.ts";

export type Addable = BuiltInType | Component;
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

const BUILT_IN: Record<BuiltInType, Category> = {
  categories: "products",
  products: "products",
  for_you: "products",
  blog: "text",
  text_picture: "text",
};

export const keyOf = (item: Addable) => (typeof item === "string" ? item : item.key);
export const categoryOf = (item: Addable): Category =>
  typeof item === "string" ? BUILT_IN[item] : item.category;

export function isUsedUp(item: Addable, used: readonly SectionForm[]): boolean {
  return typeof item === "string" && used.filter((s) => s.type === item).length >= MOST[item];
}

const fold = (text: string) => text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

export const matches = (search: string, texts: readonly string[]) => {
  const all = fold(texts.join(" "));
  return fold(search)
    .split(/\s+/)
    .every((word) => all.includes(word));
};
