import type { Schemas } from "./api.ts";
import type { Texts } from "./home-page.ts";

export type Component = Schemas["Component"];
export type Setting = Schemas["ComponentSetting"];
export type Values = Record<string, unknown>;
export type Picture = Schemas["HomeImage"];
export interface ButtonValue {
  label: Texts;
  href: string;
}

const record = (value: unknown): Values =>
  typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Values) : {};

export const textsOf = (value: unknown): Texts =>
  Object.fromEntries(
    Object.entries(record(value)).filter(([, t]) => typeof t === "string"),
  ) as Texts;
export const textOf = (value: unknown) => (typeof value === "string" ? value : "");
export const idsOf = (value: unknown): string[] =>
  Array.isArray(value) ? value.filter((id) => typeof id === "string") : [];
export const itemsOf = (value: unknown): Values[] =>
  Array.isArray(value) ? value.map(record) : [];
export function pictureOf(value: unknown): Picture | undefined {
  const { asset_id, alt, decorative } = record(value);
  if (typeof asset_id !== "string") return undefined;
  return { asset_id, alt: textsOf(alt), decorative: decorative === true };
}
export function buttonOf(value: unknown): ButtonValue {
  const { label, href } = record(value);
  return { label: textsOf(label), href: textOf(href) };
}

export const isBlank = (value: unknown): boolean => {
  if (typeof value === "string") return !value.trim();
  if (typeof value === "object" && value !== null) return Object.values(value).every(isBlank);
  return value === undefined || value === null;
};

export function shownText(names: Texts, language: string): string {
  return names[language] ?? names[language.slice(0, 2)] ?? names.en ?? "";
}

export function textPlaces(
  settings: readonly Setting[],
  values: Values,
  at = "",
): [string, Texts][] {
  return settings.flatMap((setting): [string, Texts][] => {
    const place = `${at}${setting.id}`;
    const value = values[setting.id];
    switch (setting.type) {
      case "text":
      case "multiline":
      case "rich_text":
        return [[place, textsOf(value)]];
      case "image": {
        const picture = pictureOf(value);
        return picture && !picture.decorative ? [[`${place}.alt`, textsOf(picture.alt)]] : [];
      }
      case "button":
        return [[`${place}.label`, buttonOf(value).label]];
      case "list":
        return itemsOf(value).flatMap((item, i) =>
          textPlaces(setting.item, item, `${place}.${i}.`),
        );
      default:
        return [];
    }
  });
}

const filled = (texts: Texts) => Object.values(texts).some((text) => text.trim());

export const untranslatedAt = (component: Component, values: Values, locale: string) =>
  textPlaces(component.settings, values).find(
    ([, texts]) => filled(texts) && !texts[locale]?.trim(),
  )?.[0];

export function titleOf(
  settings: readonly Setting[],
  values: Values,
  languages: readonly string[],
): string {
  for (const [place, texts] of textPlaces(settings, values)) {
    if (settingAt(settings, place)?.setting.type === "rich_text") continue;
    const text = [...languages, ...Object.keys(texts)].map((l) => texts[l]?.trim()).find(Boolean);
    if (text) return text;
  }
  return "";
}

export function settingAt(
  settings: readonly Setting[],
  place: string,
): { setting: Setting; part?: string } | undefined {
  const [id, ...rest] = place.split(".");
  const setting = settings.find((s) => s.id === id);
  if (setting?.type === "list" && rest.length > 1)
    return settingAt(setting.item, rest.slice(1).join("."));
  return setting && { setting, ...(rest[0] && { part: rest[0] }) };
}

export const valueAt = (values: Values, place: string): unknown =>
  place.split(".").reduce<unknown>((value, key) => Object(value)[key], values);

export const LIMITS = { label: 30, alt: 300, richText: 5000, lines: 20 };

const TEXTS = ["text", "multiline", "rich_text"];

/** Then its description is the only name of the link. */
export const linkedOnlyByPicture = (settings: readonly Setting[], values: Values): boolean =>
  settings.some((s) => s.type === "url" && !isBlank(values[s.id])) &&
  !settings.some((s) => TEXTS.includes(s.type) && !isBlank(values[s.id]));

export function placeProblem(component: Component, values: Values, place: string, locale = "") {
  const { setting, part } = settingAt(component.settings, place) ?? {};
  if (!setting) return undefined;
  const value = valueAt(values, place);
  const say = <K extends string>(key: K, limits: Record<string, number> = {}) => ({ key, limits });
  if (part === "alt") {
    const [list, item] = place.split(".");
    const inList = component.settings.find((s) => s.id === list && s.type === "list");
    const only = inList
      ? linkedOnlyByPicture(
          (inList as Extract<Setting, { type: "list" }>).item,
          itemsOf(values[inList.id])[Number(item)] ?? {},
        )
      : linkedOnlyByPicture(component.settings, values);
    return say(only ? "components.describeLink" : "homePage.describe");
  }
  if (part === "href" || setting.type === "url") return say("errors.invalid_href");
  if (part === "label") return say("homePage.tooLong", { max: LIMITS.label });
  switch (setting.type) {
    case "text":
      return say("homePage.tooLong", { max: setting.max });
    case "multiline": {
      const lines = (textsOf(value)[locale] ?? "").split("\n").filter((line) => line.trim());
      return lines.length > LIMITS.lines
        ? say("homePage.tooManyParagraphs", { max: LIMITS.lines })
        : say("homePage.tooLong", { max: setting.max });
    }
    case "rich_text":
      return say("homePage.tooLong", { max: LIMITS.richText });
    case "number":
      return say("components.numberRange", { min: setting.min, max: setting.max });
    case "list":
    case "products": {
      const extra = (Array.isArray(value) ? value.length : 0) - setting.max;
      return extra > 0 ? say("components.tooMany", { extra, max: setting.max }) : undefined;
    }
    default:
      return undefined;
  }
}
