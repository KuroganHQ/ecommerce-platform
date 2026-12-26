import { type BaseDict, flatten } from "@solid-primitives/i18n";
import type { Dictionary } from "./en.ts";

type Keys<T, Path extends string = ""> = {
  [K in keyof T & string]: T[K] extends string ? `${Path}${K}` : Keys<T[K], `${Path}${K}.`>;
}[keyof T & string];

export type TextKey = Keys<Dictionary>;

export const flatTexts = (texts: Dictionary) =>
  flatten(texts as BaseDict) as Record<TextKey, string>;
