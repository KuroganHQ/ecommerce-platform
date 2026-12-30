import type { Schemas } from "./api.ts";
import { type MenuEntry, pageState } from "./content-form.ts";
import {
  type PageForm,
  type SectionForm,
  TEXT_LIMITS,
  type Texts,
  textLength,
} from "./home-page.ts";

const PARTS = ["heading", "text", "image", "button"] as const;
type Part = (typeof PARTS)[number];
const WHERE = [
  "header",
  "footer",
  "strip",
  "home",
  "product",
  "category",
  "page",
  "blog",
  "search",
  "other",
] as const;
type Where = (typeof WHERE)[number];
const SLUG = /^[a-z0-9-]{1,200}$/;

export interface MenuPlace {
  kind: "menu";
  menu: "main" | "footer";
  at?: number[];
  of?: number[];
  words?: string;
}
export interface PagePlace {
  kind: "page" | "post";
  slug?: string;
  part?: "title" | "image";
  block?: number;
  of?: number;
  /** The section of the page, and what of it. */
  section?: string;
  at?: Part;
}
export interface Languages {
  locale: string;
  marketLocale: string;
}
export interface TextPlace extends PagePlace, Languages {
  slug: string;
}
export const inLanguage = (names: Record<string, string>, { locale, marketLocale }: Languages) =>
  names[locale] ?? names[marketLocale] ?? Object.values(names)[0];
export type Elsewhere =
  | { kind: "logo" }
  | { kind: "home" }
  | { kind: "category" }
  | { kind: "theme"; where: Where }
  | { kind: "product"; id: string }
  | MenuPlace
  | PagePlace;
export type PreviewPlace = { kind: "section"; id: string; part?: Part; block?: number } | Elsewhere;

export interface PreviewText {
  id: string;
  part: Part;
  text: string;
  changed: boolean;
  locale: string;
  /** The path of the page; the home page without one. */
  page?: string;
}
export type PageTitle = Omit<PreviewText, "locale">;

const UUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

const numbers = (sent: unknown): sent is number[] =>
  Array.isArray(sent) && sent.every((n) => typeof n === "number");

export function readPlace(sent: unknown): PreviewPlace | undefined {
  if (typeof sent !== "object" || sent === null) return undefined;
  const { kind, id, part, menu, at, of, slug, section, block, words, where } = sent as Record<
    string,
    unknown
  >;
  if (kind === "section" && typeof id === "string")
    return { kind, id, part: PARTS.find((p) => p === part) };
  if (kind === "product") return typeof id === "string" && UUID.test(id) ? { kind, id } : undefined;
  if (kind === "menu")
    return {
      kind,
      menu: menu === "footer" ? menu : "main",
      ...(numbers(at) && numbers(of) && typeof words === "string" && { at, of, words }),
    };
  if (kind === "page" || kind === "post")
    return {
      kind,
      ...(typeof slug === "string" && SLUG.test(slug) && { slug }),
      ...((part === "title" || part === "image") && { part }),
      ...(typeof block === "number" && typeof of === "number" && { block, of }),
      ...(typeof section === "string" && { section, at: PARTS.find((p) => p === at) }),
    };
  if (kind === "theme") return { kind, where: WHERE.find((w) => w === where) ?? "other" };
  return kind === "logo" || kind === "category" ? { kind } : undefined;
}

const FIELDS: Record<SectionForm["type"] | "hero", Partial<Record<Part, string>>> = {
  hero: { heading: "title", text: "subtitle", image: "image", button: "cta" },
  categories: { heading: "heading", image: "category_ids", button: "category_ids" },
  products: { heading: "heading" },
  for_you: {},
  blog: { heading: "heading" },
  text_picture: { heading: "heading", text: "text", image: "image", button: "label" },
  component: {},
  page_text: {},
};
export const fieldAt = (type: keyof typeof FIELDS, part: Part | undefined) =>
  part && FIELDS[type][part];

export function previewTexts(
  now: PageForm,
  saved: PageForm,
  locale: string,
  page = "/",
): PreviewText[] {
  const shown = (
    id: string,
    part: Part,
    field: string,
    typed: Texts,
    before: Texts | undefined,
  ): PreviewText[] => {
    const text = typed[locale]?.trim() ?? "";
    const shows = text && textLength(text) <= (TEXT_LIMITS[field] ?? 0);
    const changed = text !== before?.[locale];
    return shows ? [{ id, part, text, changed, locale, ...(page !== "/" && { page }) }] : [];
  };
  const hero = (part: Part, field: "title" | "subtitle" | "cta") =>
    shown("hero", part, field, now.hero?.[field] ?? {}, saved.hero?.[field]);
  return [
    ...hero("heading", "title"),
    ...hero("text", "subtitle"),
    ...hero("button", "cta"),
    ...now.sections.flatMap((s) => {
      const before = saved.sections.find(({ id }) => id === s.id);
      return [
        ...shown(s.id, "heading", "heading", s.heading, before?.heading),
        ...shown(s.id, "button", "label", s.label, before?.label),
      ];
    }),
  ];
}

export function entryAt(
  items: MenuEntry[],
  { at = [], of = [], words }: MenuPlace,
  shownName: (entry: MenuEntry) => string | undefined,
): [number] | [number, number] | undefined {
  const [i, j] = at;
  if (i === undefined || items.length !== of[0] || !items[i]) return undefined;
  const children = items[i].children ?? [];
  if (j !== undefined && children.length !== of[1]) return undefined;
  const entry = j === undefined ? items[i] : children[j];
  if (!entry || shownName(entry)?.replace(/\s+/g, " ").trim() !== words) return undefined;
  return j === undefined ? [i] : [i, j];
}

export function pageAt(
  pages: Schemas["PageSummary"][],
  { kind, slug, locale, marketLocale }: TextPlace,
):
  | (Pick<Schemas["PageSummary"], "id" | "kind"> & { title: string; shownLocale: string })
  | undefined {
  const known = pages.filter(
    (p) =>
      pageState(p) === "published" &&
      (p.kind === "blog_post") === (kind === "post") &&
      Object.values(p.slug).includes(slug),
  );
  const own = [locale, marketLocale].map((l) => known.find((p) => p.slug[l] === slug));
  const page = own.find(Boolean) ?? (known.length === 1 ? known[0] : undefined);
  const shown = [locale, marketLocale, ...Object.keys(page?.slug ?? {}).sort()];
  const text = shown.find((l) => page?.slug[l]);
  if (!page || !text) return undefined;
  return { id: page.id, kind: page.kind, title: page.title[text] ?? "", shownLocale: text };
}
