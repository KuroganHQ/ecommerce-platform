import type { Schemas } from "./api.ts";
import { ApiError } from "./authed-fetch.ts";
import type { Component, Values } from "./component-form.ts";
import { type Block, isBlankBlock, type PageState, pageState } from "./content-form.ts";
import { HERO_FIELDS } from "./experiments.ts";
import { compactI18n } from "./product-form.ts";

export type Texts = Record<string, string>;
export type Home = Schemas["HomeEditor"];
type Section = Schemas["HomeSection"];
type Image = Schemas["HomeImage"];
type Source = Schemas["ProductSource"];
export type Revision = Schemas["HomeRevision"];
export type InShop = Pick<Revision, "status" | "published_at">;
export const inShop = ({ status, published_at }: InShop): InShop => ({ status, published_at });
const sameState = (a: InShop, b: InShop) =>
  (a.status ?? null) === (b.status ?? null) &&
  (a.published_at ?? null) === (b.published_at ?? null);
export const sameRevision = (a: Revision, b: Revision) =>
  (a.live ?? null) === (b.live ?? null) &&
  (a.draft ?? null) === (b.draft ?? null) &&
  sameState(a, b);

export const overtakes = (now: Revision, mine: Revision) =>
  (now.draft ?? null) !== (mine.draft ?? null) ||
  (!now.draft && (now.live ?? null) !== (mine.live ?? null));

export const liveChanges = (from: Revision, now: Revision): ("content" | PageState)[] => [
  ...((from.live ?? null) === (now.live ?? null) ? [] : ["content" as const]),
  ...(sameState(from, now) ? [] : [pageState({ ...now, status: now.status ?? undefined })]),
];

export type SectionType = Exclude<Section["type"], "hero">;

export interface PictureForm {
  image: string;
  alt: Texts;
  decorative: boolean;
}

export interface HeroForm extends PictureForm {
  title: Texts;
  subtitle: Texts;
  cta: Texts;
}

export interface SectionForm extends PictureForm {
  id: string;
  type: SectionType;
  hidden: boolean;
  markets: string[];
  layout: Schemas["CategoryLayout"] | Schemas["ProductLayout"];
  heading: Texts;
  text: Texts;
  label: Texts;
  href: string;
  imageSide: Schemas["ImageSide"];
  categoryIds: string[];
  source: Source["kind"];
  sourceId: string;
  productIds: string[];
  component: string;
  settings: Values;
  blocks: Record<string, Block[]>;
}

export interface PageForm {
  hero?: HeroForm;
  sections: SectionForm[];
}

export const HERO_LIMITS = { title: 80, subtitle: 200, cta: 30 } as const;
export const TEXT_LIMITS: Record<string, number> = {
  ...HERO_LIMITS,
  heading: 60,
  text: 600,
  label: 30,
  alt: 300,
};
export const MAX_PARAGRAPHS = 4;
export const MAX_PRODUCTS = 8;
export const MAX_CATEGORIES = { large: 3, small: 12 };
export const MAX_SECTIONS = 12;
export type BuiltInType = Exclude<SectionType, "component">;
export const MOST: Record<BuiltInType, number> = {
  categories: 2,
  products: 3,
  for_you: 1,
  blog: 1,
  text_picture: 4,
  page_text: 1,
};

export const componentOf = (home: Pick<Home, "components">, section: SectionForm | undefined) =>
  section?.type === "component"
    ? home.components.find((c) => c.key === section.component)
    : undefined;

const pictureForm = (image: Image | null | undefined): PictureForm => ({
  image: image?.asset_id ?? "",
  alt: image?.alt ?? {},
  decorative: image?.decorative ?? false,
});

const pictureInput = ({ image, alt, decorative }: PictureForm): { image?: Image } => {
  if (!image) return {};
  if (decorative) return { image: { asset_id: image, alt: {}, decorative } };
  return { image: { asset_id: image, alt: compactI18n(alt) } };
};

export const heroForm = (hero: Schemas["HomeHero"]): HeroForm => ({
  title: hero.title ?? {},
  subtitle: hero.subtitle ?? {},
  cta: hero.cta ?? {},
  ...pictureForm(hero.image),
});

const filled = (texts: Texts) => Object.keys(compactI18n(texts)).length > 0;

export function heroInput(form: HeroForm): Schemas["HomeHero"] {
  const input: Schemas["HomeHero"] = pictureInput(form);
  for (const field of HERO_FIELDS) if (filled(form[field])) input[field] = compactI18n(form[field]);
  return input;
}

export const blankSection = (type: SectionType): SectionForm => ({
  id: `s-${crypto.randomUUID().replaceAll("-", "")}`,
  type,
  hidden: false,
  markets: [],
  layout: type === "categories" ? "large" : "row",
  heading: {},
  text: {},
  label: {},
  href: "",
  ...pictureForm(undefined),
  imageSide: "right",
  categoryIds: [],
  source: "automatic",
  sourceId: "",
  productIds: [],
  component: "",
  settings: {},
  blocks: {},
});

export const componentSection = ({ key }: Component): SectionForm => ({
  ...blankSection("component"),
  component: key,
});

export function sectionForm(section: Section): SectionForm {
  if (section.type === "hero") throw new Error("The hero is not one of the sections under it");
  const { id, type, hidden = false, markets = [] } = section;
  const form = { ...blankSection(type), id, hidden, markets };
  if ("heading" in section) form.heading = section.heading ?? {};
  if ("layout" in section) form.layout = section.layout;
  if (section.type === "categories") form.categoryIds = section.category_ids ?? [];
  if (section.type === "products") {
    const { source } = section;
    form.source = source.kind;
    if ("id" in source) form.sourceId = source.id;
    if ("product_ids" in source) form.productIds = source.product_ids;
  }
  if (section.type === "component") {
    form.component = section.component;
    form.settings = section.settings ?? {};
  }
  if (section.type === "page_text") form.blocks = section.blocks ?? {};
  if (section.type === "text_picture") {
    Object.assign(form, pictureForm(section.image));
    form.text = section.text;
    form.imageSide = section.image_side ?? "right";
    form.label = section.button?.label ?? {};
    form.href = section.button?.href ?? "";
  }
  return form;
}

const describes = (p: PictureForm): "alt"[] => (p.image && !p.decorative ? ["alt"] : []);
export const heroTexts = (hero: HeroForm) => [...HERO_FIELDS, ...describes(hero)] as const;
export const storyTexts = (s: SectionForm) =>
  ["heading", "text", ...describes(s), "label"] as const;

export function untranslated(form: HeroForm | SectionForm, locale: string): string | undefined {
  if ("type" in form && form.type === "page_text") return "blocks";
  const texts: [string, Texts][] =
    "title" in form
      ? heroTexts(form).map((field) => [field, form[field]])
      : storyTexts(form).map((field) => [field, form[field]]);
  return texts.find(([, by]) => filled(by) && !by[locale]?.trim())?.[0];
}

const sourceInput = (form: SectionForm): Source => {
  const { source: kind, sourceId: id, productIds: product_ids } = form;
  if (kind === "picked") return { kind, product_ids };
  return kind === "category" || kind === "collection" ? { kind, id } : { kind };
};

export function sectionInput(form: SectionForm): Section {
  const { id, type, layout } = form;
  const base = {
    id,
    ...(form.hidden && { hidden: true }),
    ...(form.markets.length > 0 && { markets: form.markets }),
  };
  const heading = filled(form.heading) ? { heading: compactI18n(form.heading) } : {};
  switch (type) {
    case "categories": {
      const picked = form.categoryIds.length > 0 && { category_ids: form.categoryIds };
      return {
        ...base,
        ...heading,
        ...picked,
        type,
        layout: layout === "small" ? layout : "large",
      };
    }
    case "products":
      return {
        ...base,
        ...heading,
        type,
        layout: layout === "grid" ? layout : "row",
        source: sourceInput(form),
      };
    case "for_you":
      return { ...base, type };
    case "blog":
      return { ...base, ...heading, type };
    case "page_text": {
      const written = Object.entries(form.blocks).map(
        ([l, blocks]) => [l, blocks.filter((b) => !isBlankBlock(b))] as const,
      );
      return { ...base, type, blocks: Object.fromEntries(written) };
    }
    case "component":
      return { ...base, type, component: form.component, settings: form.settings };
    case "text_picture": {
      const href = form.href.trim();
      const button = (filled(form.label) || href) && {
        button: { label: compactI18n(form.label), href },
      };
      return {
        ...base,
        ...pictureInput(form),
        ...button,
        type,
        heading: compactI18n(form.heading),
        text: compactI18n(form.text),
        image_side: form.imageSide,
      };
    }
  }
}

interface Sections {
  hero?: Schemas["HomeHero"];
  sections: Section[];
}

export const pageForm = ({ hero, sections }: Sections): PageForm => ({
  ...(hero && { hero: heroForm(hero) }),
  sections: sections.map(sectionForm),
});

export function apart(list: readonly Section[]): Sections {
  const [first, ...rest] = list;
  if (first?.type !== "hero") return { sections: [...list] };
  const { id: _id, type: _type, hidden: _hidden, markets: _markets, ...hero } = first;
  return { hero, sections: rest };
}

export const together = ({ hero, sections }: Sections): Section[] => [
  ...(hero ? [{ id: "hero", type: "hero" as const, ...hero }] : []),
  ...sections,
];

export const ordered = (value: unknown) =>
  JSON.stringify(value, (_, v: unknown) =>
    v && typeof v === "object" ? Object.fromEntries(Object.entries(v).sort()) : v,
  );

export const sameHero = (a: HeroForm | undefined, b: HeroForm | undefined) =>
  ordered(a && heroInput(a)) === ordered(b && heroInput(b));

export function emptyShows(texts: Texts, locale: string): "standard" | "other" | undefined {
  const { [locale]: own, ...others } = compactI18n(texts);
  if (Object.keys(others).length === 0) return "standard";
  return own ? undefined : "other";
}

export interface Place {
  section: string;
  field?: string;
  locale?: string;
}

const LANGUAGE = /^[a-z]{2}(-[A-Z]{2})?$/;

export function refusedPlace(error: unknown): Place | undefined {
  if (!(error instanceof ApiError) || !error.field) return undefined;
  const [section = "", ...path] = error.field.split(".");
  const locale = path.length > 1 && LANGUAGE.test(path.at(-1) ?? "") ? path.pop() : undefined;
  return { section, ...(path.length > 0 && { field: path.join(".") }), ...(locale && { locale }) };
}

export const textLength = (text: string) => [...text.trim()].length;

export function textProblem(field: string, text: string) {
  const max = TEXT_LIMITS[field] ?? 0;
  if (textLength(text) > max) return { key: "homePage.tooLong", max } as const;
  if (text.split("\n").filter((line) => line.trim()).length > MAX_PARAGRAPHS)
    return { key: "homePage.tooManyParagraphs", max: MAX_PARAGRAPHS } as const;
  return { key: field === "alt" ? "homePage.describe" : "homePage.fillIn", max } as const;
}

export function toggleMarket(
  chosen: readonly string[],
  all: readonly string[],
  id: string,
  on: boolean,
): string[] {
  const shown = all.filter((m) => (m === id ? on : chosen.length === 0 || chosen.includes(m)));
  return shown.length === all.length ? [] : shown;
}
