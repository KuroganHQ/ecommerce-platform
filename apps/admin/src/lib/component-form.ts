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

/** Values come from an older version of the component too, so each is read for what it is. */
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

/** Every text that is there for a language, with its place: `logos.0.image.alt`. */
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

/** The first text that is filled in, but not in this language. */
export const untranslatedAt = (component: Component, values: Values, locale: string) =>
  textPlaces(component.settings, values).find(
    ([, texts]) => filled(texts) && !texts[locale]?.trim(),
  )?.[0];

/** The first plain text of the component or of one item, to tell it from the others. */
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

/** The setting at a place the server names, and the part of it: `alt`, `label` or `href`. */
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

const BUTTON_MAX = 30;

/** What to say about a refused value; `undefined` leaves it to the words of the refusal. */
export function placeProblem(
  component: Component,
  place: string,
):
  | {
      key:
        | "homePage.describe"
        | "homePage.tooLong"
        | "errors.invalid_href"
        | "components.numberRange";
      limits: Record<string, number>;
    }
  | undefined {
  const { setting, part } = settingAt(component.settings, place) ?? {};
  if (!setting) return undefined;
  if (part === "alt") return { key: "homePage.describe", limits: {} };
  if (part === "href" || setting.type === "url") return { key: "errors.invalid_href", limits: {} };
  if (part === "label") return { key: "homePage.tooLong", limits: { max: BUTTON_MAX } };
  if (setting.type === "text" || setting.type === "multiline")
    return { key: "homePage.tooLong", limits: { max: setting.max } };
  if (setting.type === "number") {
    const { min, max } = setting;
    return { key: "components.numberRange", limits: { min, max } };
  }
  return undefined;
}

export const LIMITS = { label: BUTTON_MAX, alt: 300 };
