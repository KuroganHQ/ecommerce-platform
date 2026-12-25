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

export function sectionsOf(
  { sections }: Schemas["HomeVersion"],
  languages: readonly string[],
): string {
  if (sections.length === 0) return t("homePage.onlyHero");
  return sections
    .map((s) => {
      const name = nameOf(sectionForm(s), languages);
      return s.hidden ? t("homePage.wasHidden", { name }) : name;
    })
    .join(" · ");
}

export function lostSections(theme: {
  data?: Schemas["RevisionDetail"];
  isError: boolean;
}): string {
  if (theme.isError) return t("homePage.themeUnchecked");
  if (!theme.data?.lost_sections.length) return "";
  const names = theme.data.lost_sections.map((s) => nameOf(sectionForm(s), contentLocales()));
  return t("homePage.themeDrops", { sections: names.join(", ") });
}
