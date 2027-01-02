import * as i18n from "@solid-primitives/i18n";
import { batch, createEffect, createMemo, createRoot, createSignal } from "solid-js";
import { formatNumber } from "../lib/analytics.ts";
import { ApiError, type PlanRefusal } from "../lib/authed-fetch.ts";
import type { Message } from "../lib/experiments.ts";
import { DraftError } from "../lib/product-form.ts";
import { SignedOutError } from "../lib/session.ts";
import type { Dictionary } from "./en.ts";
import { LOCALES, type Locale, locale, setLocale as storeLocale } from "./locale.ts";
import { pluralForm } from "./plural.ts";

export { LOCALES, type Locale, locale } from "./locale.ts";

type Paths<T> = {
  [K in keyof T & string]: T[K] extends string ? K : `${K}.${Paths<T[K]>}`;
}[keyof T & string];
export type TextKey = Paths<Dictionary>;

export type PluralKey = { [K in TextKey]: K extends `${infer P}.few` ? P : never }[TextKey];

const download: Record<Locale, () => Promise<Dictionary>> = {
  cs: async () => (await import("./cs.ts")).cs,
  sk: async () => (await import("./sk.ts")).sk,
  en: async () => (await import("./en.ts")).en,
};
const [dictionary, setDictionary] = createSignal(await download[locale()]());
const { flat, dateFmt } = createRoot(() => {
  createEffect(() => {
    document.documentElement.lang = locale();
  });
  return {
    flat: createMemo(() => i18n.flatten(dictionary())),
    dateFmt: createMemo(
      () => new Intl.DateTimeFormat(locale(), { dateStyle: "medium", timeStyle: "short" }),
    ),
  };
});

/** `t("products.title")`, `t("staff.invited", { email })`. Keys are type-checked. */
export const t = i18n.translator(flat, i18n.resolveTemplate);

let wanted = locale();
let reportFailure = () => {};

export function onLocaleFailure(listener: () => void): void {
  reportFailure = listener;
}

export async function setLocale(next: Locale): Promise<void> {
  wanted = next;
  const texts = await download[next]().catch(() => null);
  if (wanted !== next) return;
  if (!texts) return reportFailure();
  batch(() => {
    setDictionary(texts);
    storeLocale(next);
  });
}

export function plural(key: PluralKey, count: number): string {
  return t(`${key}.${pluralForm(count, locale())}`, {
    count: formatNumber(count, locale()),
  });
}

/** Content locales in the order to prefer for display names. */
export function contentLocales(): string[] {
  return [locale(), ...LOCALES.filter((l) => l !== locale())];
}

export function languageName(code: string): string {
  const known = LOCALES.find((l) => l === code.slice(0, 2));
  return known ? t(`common.locale_${known}`) : code;
}

/** The language as a word inside a sentence: "Czech", "čeština". */
export function languageInText(code: string): string {
  return new Intl.DisplayNames([locale()], { type: "language" }).of(code) ?? code;
}

export function productName(name: Record<string, string>): string {
  for (const l of contentLocales()) if (name[l]) return name[l];
  return Object.values(name)[0] ?? t("products.untitled");
}

export const say = (m: Message) => t(m.key, m.params);

/** Plans have the same names in every language. */
export const planName = (plan: string) => plan.charAt(0).toUpperCase() + plan.slice(1);

/** What the plan refused, in numbers, and the plan that allows it. */
function planSentence(r: PlanRefusal): string {
  if (r.what === "experiments" || r.what === "theme_code") return t(`billing.lacks.${r.what}`);
  const what = (["products", "staff", "markets", "emails"] as const).find((w) => w === r.what);
  if (!what) return t("errors.generic", { code: r.what });
  const n = (value: number | null | undefined) => formatNumber(value ?? 0, locale());
  const numbers = {
    used: n(r.used),
    allowed: n(r.allowed),
    needed: n(r.needed),
    left: n(Math.max(0, (r.allowed ?? 0) - (r.used ?? 0))),
  };
  const plan = r.plan && planName(r.plan);
  const more = plan ? t("billing.larger", { plan }) : t("billing.largest");
  return `${t(`billing.full.${what}`, numbers)} ${more}`;
}

/** A user-facing message for any error thrown by the API layer. */
export function errorMessage(err: unknown): string {
  if (err instanceof ApiError && err.plan) return planSentence(err.plan);
  if (err instanceof ApiError || err instanceof DraftError) {
    const key = `errors.${err.code}`;
    const known = flat()[key as keyof ReturnType<typeof flat>];
    if (err.code === "payu_open_payments" && "field" in err && err.field)
      return t("errors.payu_open_payments", { until: formatDate(err.field) });
    if (err.code === "theme_too_large" && "field" in err && err.field)
      return t("errors.theme_too_large", {
        size: formatNumber(Math.ceil(Number(err.field) / 104_857.6) / 10, locale()),
      });
    if (typeof known === "string") return known;
    return t("errors.generic", { code: err.code });
  }
  if (err instanceof SignedOutError) return t("errors.reauth_required");
  if (err instanceof TypeError) return t("errors.network");
  return t("errors.generic", { code: "unknown" });
}

export function formatDateTime(iso: string): string {
  return dateFmt().format(new Date(iso));
}

export function formatRecent(iso: string, now = new Date()): string {
  const at = new Date(iso);
  const time = new Intl.DateTimeFormat(locale(), { timeStyle: "short" }).format(at);
  const date = (d: Date) => Date.UTC(d.getFullYear(), d.getMonth(), d.getDate());
  const daysAgo = (date(now) - date(at)) / 86_400_000;
  if (daysAgo === 0 || daysAgo === 1) {
    const day = new Intl.RelativeTimeFormat(locale(), { numeric: "auto" }).format(-daysAgo, "day");
    return `${day.charAt(0).toLocaleUpperCase(locale())}${day.slice(1)} ${time}`;
  }
  const day = new Intl.DateTimeFormat(locale(), {
    day: "numeric",
    month: "short",
    year: at.getFullYear() === now.getFullYear() ? undefined : "numeric",
  }).format(at);
  return `${day} ${time}`;
}

export function formatDate(iso: string): string {
  return new Intl.DateTimeFormat(locale(), { dateStyle: "medium" }).format(new Date(iso));
}

export function formatDay(iso: string): string {
  return new Intl.DateTimeFormat(locale(), { day: "numeric", month: "short" }).format(
    new Date(iso),
  );
}
