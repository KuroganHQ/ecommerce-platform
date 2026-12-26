import type { Schemas } from "./api.ts";
import { type Home, type PageForm, pageForm, type Texts } from "./home-page.ts";
import type { Changes } from "./look.ts";
import type { PreviewText } from "./preview-place.ts";
import { tokenGroups } from "./themes.ts";

export type HomeText = Schemas["HomeText"];
export type DirectChange = Schemas["DirectChange"];

const HERO_FIELD = { heading: "title", text: "subtitle", button: "cta" } as const;
const SECTION_FIELD = { heading: "heading", text: "text", button: "label" } as const;

export const lookOf = ({ tokens }: DirectChange): Changes =>
  Object.fromEntries(
    Object.entries(tokenGroups(tokens)).flatMap(([group, values]) =>
      Object.entries(values).map(([key, value]) => [`${group}.${key}`, value]),
    ),
  );

export const madeForNow = (
  { made_for }: DirectChange,
  look: Schemas["LookEditor"],
  home: Home,
): boolean =>
  made_for.theme === look.revision_id &&
  made_for.look === (look.version ?? null) &&
  made_for.home === (home.revision.live ?? null);

const livePage = (home: Home): PageForm => pageForm({ ...home, draft: undefined });

function textsAt(page: PageForm, home: Home, { section, part }: HomeText): Texts | undefined {
  if (section !== "hero") return page.sections.find((s) => s.id === section)?.[SECTION_FIELD[part]];
  const field = HERO_FIELD[part];
  const own = page.hero[field];
  return Object.keys(own).length > 0 ? own : (home.standard[field] ?? {});
}

export const textNow = (home: Home, text: HomeText): string | undefined =>
  textsAt(livePage(home), home, text)?.[text.locale];

export function alsoShownIn(home: Home, text: HomeText): string[] {
  const own = textsAt(livePage(home), home, text) ?? {};
  return Object.keys(home.standard.title ?? {}).filter((l) => l !== text.locale && !own[l]?.trim());
}

export const shownTexts = (texts: readonly HomeText[]): PreviewText[] =>
  texts.map(({ section, part, text, locale }) => ({
    id: section,
    part,
    text,
    locale,
    changed: true,
  }));
