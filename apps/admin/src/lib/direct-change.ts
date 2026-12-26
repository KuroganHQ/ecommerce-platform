import type { Schemas } from "./api.ts";
import { type Home, type PageForm, pageForm, type Texts } from "./home-page.ts";
import type { Changes } from "./look.ts";
import type { PreviewText } from "./preview-place.ts";
import { tokenGroups } from "./themes.ts";

export type WishAnswer = Schemas["AiThemeWishAnswer"];
export type HomeText = Schemas["HomeText"];
export interface DirectChange {
  look: Changes;
  texts: HomeText[];
}

const HERO_FIELD = { heading: "title", text: "subtitle", button: "cta" } as const;
const SECTION_FIELD = { heading: "heading", text: "text", button: "label" } as const;

export function directChange({ tokens, texts }: Extract<WishAnswer, { answer: "changes" }>) {
  const look = Object.entries(tokenGroups(tokens)).flatMap(([group, values]) =>
    Object.entries(values).map(([key, value]) => [`${group}.${key}`, value]),
  );
  return { look: Object.fromEntries(look) as Changes, texts };
}

const samePlace = (a: HomeText, b: HomeText) =>
  a.section === b.section && a.part === b.part && a.locale === b.locale;

export const together = (before: DirectChange, next: DirectChange): DirectChange => ({
  look: { ...before.look, ...next.look },
  texts: [...before.texts.filter((t) => !next.texts.some((n) => samePlace(t, n))), ...next.texts],
});

export const isEmpty = ({ look, texts }: DirectChange) =>
  Object.keys(look).length === 0 && texts.length === 0;

const livePage = (home: Home): PageForm => pageForm({ ...home, draft: undefined });

function textsAt(page: PageForm, home: Home, { section, part }: HomeText): Texts | undefined {
  if (section !== "hero") return page.sections.find((s) => s.id === section)?.[SECTION_FIELD[part]];
  const field = HERO_FIELD[part];
  const own = page.hero[field];
  return Object.keys(own).length > 0 ? own : (home.standard[field] ?? {});
}

export function withTexts(home: Home, texts: readonly HomeText[]): PageForm {
  const page = livePage(home);
  for (const text of texts) {
    const now = { ...textsAt(page, home, text), [text.locale]: text.text };
    const section = page.sections.find((s) => s.id === text.section);
    if (text.section === "hero") page.hero[HERO_FIELD[text.part]] = now;
    else if (section) section[SECTION_FIELD[text.part]] = now;
  }
  return page;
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
