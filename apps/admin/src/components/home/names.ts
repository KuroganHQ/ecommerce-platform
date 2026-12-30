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

const storedName = (
  s: Schemas["HomeSection"],
  languages: readonly string[],
  components: readonly Component[],
) => (s.type === "hero" ? typeName("hero") : nameOf(sectionForm(s), languages, components));

export function sectionsOf(
  sections: readonly Schemas["HomeSection"][],
  languages: readonly string[],
  components: readonly Component[],
): string {
  return sections
    .map((s) => {
      const name = storedName(s, languages, components);
      return s.hidden ? t("homePage.wasHidden", { name }) : name;
    })
    .join(" · ");
}

export function lostSections(theme: {
  data?: Schemas["RevisionDetail"];
  isError: boolean;
}): string {
  if (theme.isError) return t("homePage.themeUnchecked");
  if (!theme.data) return "";
  const { lost_sections, lost_on_pages, lost_components } = theme.data;
  const names = (sections: typeof lost_sections) =>
    [...new Set(sections.map((s) => storedName(s, contentLocales(), lost_components)))].join(", ");
  return [
    lost_sections.length && t("homePage.themeDrops", { sections: names(lost_sections) }),
    lost_on_pages?.length && t("sectionEditor.themeDrops", { sections: names(lost_on_pages) }),
  ]
    .filter(Boolean)
    .join(" ");
}
