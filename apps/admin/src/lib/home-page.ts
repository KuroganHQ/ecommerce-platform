import type { Schemas } from "./api.ts";
import { HERO_FIELDS } from "./experiments.ts";
import { compactI18n } from "./product-form.ts";

type Texts = Record<string, string>;

export interface HeroForm {
  title: Texts;
  subtitle: Texts;
  cta: Texts;
  image: string;
  alt: Texts;
}

export const HERO_LIMITS = { title: 80, subtitle: 200, cta: 30 } as const;

export const heroForm = (hero: Schemas["HomeHero"]): HeroForm => ({
  title: hero.title ?? {},
  subtitle: hero.subtitle ?? {},
  cta: hero.cta ?? {},
  image: hero.image?.asset_id ?? "",
  alt: hero.image?.alt ?? {},
});

export function heroInput(form: HeroForm): Schemas["HomeHero"] {
  const input: Schemas["HomeHero"] = {};
  for (const field of HERO_FIELDS) {
    const texts = compactI18n(form[field]);
    if (Object.keys(texts).length > 0) input[field] = texts;
  }
  if (form.image) input.image = { asset_id: form.image, alt: compactI18n(form.alt) };
  return input;
}

const ordered = (hero: Schemas["HomeHero"]) =>
  JSON.stringify(hero, (_, v: unknown) =>
    v && typeof v === "object" ? Object.fromEntries(Object.entries(v).sort()) : v,
  );

export const sameHero = (a: HeroForm, b: HeroForm) =>
  ordered(heroInput(a)) === ordered(heroInput(b));

export function emptyShows(texts: Texts, locale: string): "standard" | "other" | undefined {
  const { [locale]: own, ...others } = compactI18n(texts);
  if (Object.keys(others).length === 0) return "standard";
  return own ? undefined : "other";
}
