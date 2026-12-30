import type { Schemas } from "./api.ts";
import { CONTENT_LOCALES } from "./product-form.ts";

export type Translation = Schemas["PageTranslation"];

const FIELDS = ["title", "slug", "excerpt", "seo_title", "seo_description"] as const;

export const inLanguage = (texts: readonly Translation[], l: string) =>
  texts.find((tr) => tr.locale === l);

const changed = (a: Translation | undefined, b: Translation | undefined) =>
  FIELDS.filter((field) => (a?.[field] ?? "") !== (b?.[field] ?? ""));

export const allLanguages = (page: Pick<Schemas["Page"], "translations">): Translation[] => [
  ...page.translations,
  ...CONTENT_LOCALES.filter((l) => !inLanguage(page.translations, l)).map((locale) => ({
    locale,
    title: "",
    slug: "",
    blocks: [],
  })),
];

export const sameTexts = (a: readonly Translation[], b: readonly Translation[]) =>
  a.every((tr) => changed(tr, inLanguage(b, tr.locale)).length === 0);

export const changedTexts = (
  typed: readonly Translation[],
  before: readonly Translation[],
): Schemas["PageTitle"][] =>
  typed.flatMap((tr) => {
    const fields = changed(tr, inLanguage(before, tr.locale));
    const texts = Object.fromEntries(fields.map((field) => [field, tr[field] ?? ""]));
    return fields.length > 0 ? [{ locale: tr.locale, ...texts }] : [];
  });

export const withoutTitle = (
  typed: readonly Translation[],
  shown: string,
): Translation | undefined => {
  const written = typed.filter(
    (tr) => FIELDS.some((field) => tr[field]?.trim()) || (tr.blocks?.length ?? 0) > 0,
  );
  if (written.length === 0) return inLanguage(typed, shown);
  return written.find((tr) => !tr.title.trim());
};

export const withTyped = (
  typed: readonly Translation[],
  before: readonly Translation[],
  now: readonly Translation[],
): Translation[] =>
  now.map((tr) => {
    const mine = inLanguage(typed, tr.locale);
    const fields = changed(mine, inLanguage(before, tr.locale));
    return { ...tr, ...Object.fromEntries(fields.map((field) => [field, mine?.[field]])) };
  });
