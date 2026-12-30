import { contentLocales, locale, t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import { type Component, shownText, titleOf } from "../../lib/component-form.ts";
import {
  type BuiltInType,
  type SectionForm,
  sectionForm,
  type Texts,
} from "../../lib/home-page.ts";

export const typeName = (type: BuiltInType | "hero") =>
  type === "hero" ? t("homePage.hero") : t(`homePage.types.${type}`);

export const componentName = (component: Component) => shownText(component.name, locale());

/** Without the components of the theme at hand, the name of the file stands in: "Logo strip". */
export function kindOf(s: SectionForm, components: readonly Component[] = []): string {
  if (s.type !== "component") return typeName(s.type);
  const known = components.find((c) => c.key === s.component);
  if (known) return componentName(known);
  const words = s.component.replaceAll("-", " ");
  return words.charAt(0).toUpperCase() + words.slice(1);
}

export const headingOf = (texts: Texts, languages: readonly string[]) =>
  [...languages, ...Object.keys(texts)].map((l) => texts[l]?.trim()).find(Boolean) ?? "";

export function detailOf(
  s: SectionForm,
  languages: readonly string[],
  components: readonly Component[] = [],
): string {
  const component = components.find((c) => c.key === s.component);
  if (component) return titleOf(component.settings, s.settings, languages);
  const heading = headingOf(s.heading, languages);
  if (heading) return heading;
  if (s.type === "categories") return t(`homePage.layouts.${s.layout}`);
  return s.type === "products" ? t(`homePage.sources.${s.source}`) : "";
}

export const nameOf = (
  s: SectionForm,
  languages: readonly string[],
  components: readonly Component[] = [],
) => [kindOf(s, components), detailOf(s, languages, components)].filter(Boolean).join(": ");

export function sectionsOf(
  { sections }: Schemas["HomeVersion"],
  languages: readonly string[],
  components: readonly Component[],
): string {
  if (sections.length === 0) return t("homePage.onlyHero");
  return sections
    .map((s) => {
      const name = nameOf(sectionForm(s), languages, components);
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
