import { t } from "../i18n/index.ts";
import { CURRENCIES, type Currency } from "./money.ts";

export type Filter<Body> = { [K in keyof Body]?: Exclude<Body[K], null> };
export type Change<F> = (change: { [K in keyof F]?: F[K] | undefined }) => void;
export type Params = Record<string, string | string[] | undefined>;

const MAX_VALUES = 50;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

function isDay(v: string): boolean {
  const at = /^\d{4}-\d{2}-\d{2}$/.test(v) ? new Date(`${v}T00:00:00Z`) : undefined;
  return !!at && !Number.isNaN(at.getTime()) && at.toISOString().startsWith(v);
}

export function reader(params: Params) {
  const text = (key: string) => [params[key] ?? []].flat()[0] || undefined;
  const several = (key: string, valid: (v: string) => boolean) => {
    const found = new Set([params[key] ?? []].flat().filter(valid));
    return found.size ? [...found].slice(0, MAX_VALUES) : undefined;
  };
  const only = (key: string, valid: (v: string) => boolean) => {
    const v = text(key);
    return v && valid(v) ? v : undefined;
  };
  const whole = (key: string) => {
    const v = only(key, (s) => /^\d{1,15}$/.test(s));
    return v === undefined ? undefined : Number(v);
  };
  return {
    text,
    several,
    whole,
    id: (key: string) => only(key, (v) => UUID.test(v)),
    ids: (key: string) => several(key, (v) => UUID.test(v)),
    day: (key: string) => only(key, isDay),
    known: <T extends string>(key: string, values: readonly T[]) =>
      several(key, (v) => values.some((value) => value === v)) as T[] | undefined,
    yesNo: (key: string) => ({ true: true, false: false })[text(key) ?? ""],
    amount: (min: string, max: string) => {
      const currency: Currency | undefined = CURRENCIES.find((c) => c === text("currency"));
      const [from, to] = [whole(min), whole(max)];
      return currency && (from !== undefined || to !== undefined)
        ? { currency, [min]: from, [max]: to }
        : {};
    },
  };
}

export const present = <T extends object>(filter: T) =>
  Object.fromEntries(Object.entries(filter).filter(([, v]) => v !== undefined));

export function rangeText(from: string | undefined, to: string | undefined): string | undefined {
  if (from && to) return from === to ? from : `${from} – ${to}`;
  if (from) return t("orders.filter.fromValue", { value: from });
  return to && t("orders.filter.toValue", { value: to });
}
