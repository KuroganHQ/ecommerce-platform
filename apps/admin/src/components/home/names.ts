import { contentLocales, t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import {
  type SectionForm,
  type SectionType,
  sectionForm,
  type Texts,
} from "../../lib/home-page.ts";

export const typeName = (type: SectionType | "hero") =>
  type === "hero" ? t("homePage.hero") : t(`homePage.types.${type}`);

export const headingOf = (texts: Texts, languages: readonly string[]) =>
  [...languages, ...Object.keys(texts)].map((l) => texts[l]?.trim()).find(Boolean) ?? "";

export function detailOf(s: SectionForm, languages: readonly string[]): string {
  const heading = headingOf(s.heading, languages);
  if (heading) return heading;
  if (s.type === "categories") return t(`homePage.layouts.${s.layout}`);
  return s.type === "products" ? t(`homePage.sources.${s.source}`) : "";
}

export const nameOf = (s: SectionForm, languages: readonly string[]) =>
  [typeName(s.type), detailOf(s, languages)].filter(Boolean).join(": ");

const storedName = (s: Schemas["HomeSection"]) => nameOf(sectionForm(s), contentLocales());

export function sectionsOf(version: Schemas["HomeVersion"]): string {
  if (version.sections.length === 0) return t("homePage.onlyHero");
  return version.sections
    .map((s) => (s.hidden ? t("homePage.wasHidden", { name: storedName(s) }) : storedName(s)))
    .join(" · ");
}

export function lostSections(theme: Schemas["RevisionDetail"] | undefined): string {
  if (!theme?.lost_sections.length) return "";
  return t("homePage.themeDrops", { sections: theme.lost_sections.map(storedName).join(", ") });
}
