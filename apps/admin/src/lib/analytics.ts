import type { Schemas } from "./api.ts";

const DAY_MS = 86_400_000;
export const SHOP_CLOCK = "Europe/Prague";
export const PRESETS = [7, 30, 90] as const;
const DEFAULT_PRESET = 30;
/** The API accepts `to` at most this many days after `from`. */
const MAX_SPAN_DAYS = 366;
const YEAR_DAYS = 365;

export interface DayRange {
  from: string;
  to: string;
}

const isoDay = (ms: number) => new Date(ms).toISOString().slice(0, 10);

/** Milliseconds of a real `YYYY-MM-DD` date (UTC midnight), else `null`. */
function dayMs(s: string | undefined): number | null {
  if (!s || !/^\d{4}-\d{2}-\d{2}$/.test(s)) return null;
  const ms = Date.parse(`${s}T00:00:00Z`);
  return Number.isNaN(ms) || isoDay(ms) !== s ? null : ms;
}

const shopClock = new Intl.DateTimeFormat("sv", { timeZone: SHOP_CLOCK });

export const shopDay = (at: string | Date) => shopClock.format(new Date(at));

/** The last `days` days, today included. */
export const presetRange = (days: number, now = new Date()): DayRange =>
  daysUntil(shopDay(now), days);

/** The calendar month before the present one. */
export function lastMonth(now = new Date()): DayRange {
  const [year = 0, month = 1] = shopDay(now).split("-").map(Number);
  return { from: isoDay(Date.UTC(year, month - 2, 1)), to: isoDay(Date.UTC(year, month - 1, 0)) };
}

export function validRange(from: string, to: string): boolean {
  const f = dayMs(from);
  const t = dayMs(to);
  return f !== null && t !== null && t >= f && t - f <= MAX_SPAN_DAYS * DAY_MS;
}

/** The range the URL asks for: a valid `from`/`to`, else a known `range` preset, else 30 days. */
export function resolveRange(
  params: { range?: string; from?: string; to?: string },
  now = new Date(),
): DayRange & { preset: number | null } {
  if (params.from && params.to && validRange(params.from, params.to)) {
    return { preset: null, from: params.from, to: params.to };
  }
  const preset = PRESETS.find((p) => String(p) === params.range) ?? DEFAULT_PRESET;
  return { preset, ...presetRange(preset, now) };
}

export const daysUntil = (to: string, days: number): DayRange => ({
  from: isoDay((dayMs(to) ?? 0) - (days - 1) * DAY_MS),
  to,
});

export function longerRange(
  range: DayRange & { preset: number | null },
): { range: string } | DayRange | undefined {
  const days = ((dayMs(range.to) ?? 0) - (dayMs(range.from) ?? 0)) / DAY_MS + 1;
  const longer = [...PRESETS, YEAR_DAYS].find((d) => d > days);
  if (!longer) return undefined;
  return range.preset === null || longer === YEAR_DAYS
    ? daysUntil(range.to, longer)
    : { range: String(longer) };
}

export interface DayValue {
  date: string;
  revenue_minor: number;
  orders: number;
}

/** Daily sales per currency with every day of the range present (days without orders are 0). */
export function dailySeries(
  rows: readonly (DayValue & { currency: string })[],
  from: string,
  to: string,
): { currency: string; days: DayValue[] }[] {
  const start = dayMs(from);
  const end = dayMs(to);
  if (start === null || end === null) return [];
  const currencies = [...new Set(rows.map((r) => r.currency))].sort();
  return currencies.map((currency) => {
    const byDay = new Map(rows.filter((r) => r.currency === currency).map((r) => [r.date, r]));
    const days: DayValue[] = [];
    for (let ms = start; ms <= end; ms += DAY_MS) {
      const date = isoDay(ms);
      const r = byDay.get(date);
      days.push({ date, revenue_minor: r?.revenue_minor ?? 0, orders: r?.orders ?? 0 });
    }
    return { currency, days };
  });
}

/** A clean axis maximum >= `v`: 1, 2, 2.5 or 5 times a power of ten. */
export function niceMax(v: number): number {
  if (v <= 0) return 1;
  const pow = 10 ** Math.floor(Math.log10(v));
  const step = [1, 2, 2.5, 5, 10].find((s) => s * pow >= v) ?? 10;
  return step * pow;
}

const TEMPLATES = [
  "home",
  "category",
  "product",
  "search",
  "page",
  "blog",
  "checkout",
  "other",
] as const;

export function templateLabel(
  template: string,
  t: (key: `dashboard.templates.${(typeof TEMPLATES)[number]}`) => string,
): string {
  const known = TEMPLATES.find((s) => s === template);
  return known ? t(`dashboard.templates.${known}`) : template;
}

export const formatNumber = (n: number, locale: string) => new Intl.NumberFormat(locale).format(n);

export const formatPercent = (n: number, locale: string, digits = 1) =>
  new Intl.NumberFormat(locale, { style: "percent", maximumFractionDigits: digits }).format(n);

export interface Measure {
  now: number | null;
  before: number | null | undefined;
}

export const changeOf = ({ now, before }: Measure): number | null =>
  now !== null && before ? now / before - 1 : null;

type Sales = Schemas["SalesTotals"];
const NO_SALES = { revenue_minor: 0, orders: 0, aov_minor: 0 };

export function salesMeasures(now: readonly Sales[], before: readonly Sales[]) {
  const currencies = new Set(
    [...now, ...before].filter((s) => s.orders > 0).map((s) => s.currency),
  );
  const compared = before.some((s) => s.orders > 0);
  return [...currencies].map((currency) => {
    const inPeriod = (period: readonly Sales[]) => {
      const s = period.find((x) => x.currency === currency) ?? NO_SALES;
      return { ...s, average: s.orders > 0 ? s.aov_minor : null };
    };
    const [n, b] = [inPeriod(now), inPeriod(before)];
    const measure = (key: "revenue_minor" | "orders" | "average"): Measure => ({
      now: n[key],
      before: compared ? b[key] : undefined,
    });
    return {
      currency,
      revenue: measure("revenue_minor"),
      orders: measure("orders"),
      average: measure("average"),
    };
  });
}

export const mainCurrency = (sales: readonly Sales[]): string | undefined =>
  [...sales].sort((a, b) => b.orders - a.orders)[0]?.currency;

type Visits = Pick<
  Schemas["PeriodTotals"],
  "page_requests" | "consented_sessions" | "conversion_rate"
>;
const visited = (v: Visits) => v.page_requests > 0 || v.consented_sessions > 0;

export function visitMeasures(now: Visits, before: Visits) {
  if (!visited(now) && !visited(before)) return undefined;
  const measure = (key: keyof Visits): Measure => ({
    now: now[key] ?? null,
    before: visited(before) ? (before[key] ?? null) : undefined,
  });
  return {
    pages: measure("page_requests"),
    visits: measure("consented_sessions"),
    conversion: measure("conversion_rate"),
  };
}

export function rateDigits({ now, before }: Measure, locale: string): number {
  if (now === null || before == null || now === before) return 1;
  const differ = (digits: number) =>
    formatPercent(now, locale, digits) !== formatPercent(before, locale, digits);
  return [1, 2].find(differ) ?? 3;
}

export const formatChange = (change: number, locale: string, digits = 0) =>
  new Intl.NumberFormat(locale, {
    style: "percent",
    maximumFractionDigits: digits,
    signDisplay: "exceptZero",
  }).format(change);

export function formatVital(metric: string, value: number, locale: string): string {
  if (metric === "CLS")
    return new Intl.NumberFormat(locale, { maximumFractionDigits: 2 }).format(value);
  if (metric === "LCP")
    return `${new Intl.NumberFormat(locale, { maximumFractionDigits: 1 }).format(value / 1000)} s`;
  return `${formatNumber(Math.round(value), locale)} ms`;
}

export type VitalRating = "good" | "needsImprovement" | "poor";

/** Core Web Vitals thresholds (p75): LCP ms, INP ms, CLS unitless. */
export const THRESHOLDS: Record<string, [number, number]> = {
  LCP: [2500, 4000],
  INP: [200, 500],
  CLS: [0.1, 0.25],
};

export function vitalRating(metric: string, p75: number): VitalRating | null {
  const limits = THRESHOLDS[metric];
  if (!limits) return null;
  if (p75 <= limits[0]) return "good";
  return p75 <= limits[1] ? "needsImprovement" : "poor";
}

/** `order.created` -> group `order`, in first-seen order. */
export function groupEvents(types: readonly string[]): { group: string; events: string[] }[] {
  const groups = new Map<string, string[]>();
  for (const e of types) {
    const g = e.split(".")[0] ?? e;
    groups.set(g, [...(groups.get(g) ?? []), e]);
  }
  return [...groups].map(([group, events]) => ({ group, events }));
}
