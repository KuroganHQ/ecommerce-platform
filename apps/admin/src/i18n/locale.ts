import { createSignal } from "solid-js";

export const LOCALES = ["cs", "sk", "en"] as const;
export type Locale = (typeof LOCALES)[number];

const KEY = "admin.locale";

function initialLocale(): Locale {
  const stored = globalThis.localStorage?.getItem(KEY);
  if (stored && (LOCALES as readonly string[]).includes(stored)) return stored as Locale;
  const nav = globalThis.navigator?.language.slice(0, 2);
  return (LOCALES as readonly string[]).includes(nav ?? "") ? (nav as Locale) : "cs";
}

const [locale, setLocaleSignal] = createSignal<Locale>(initialLocale());

export { locale };

export function setLocale(l: Locale): void {
  localStorage.setItem(KEY, l);
  setLocaleSignal(l);
}
