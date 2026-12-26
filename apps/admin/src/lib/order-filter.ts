import { t } from "../i18n/index.ts";
import type { Schemas } from "./api.ts";
import { CURRENCIES } from "./money.ts";

type Body = Schemas["OrderFilter"];
export type OrderFilter = { [K in keyof Body]: Exclude<Body[K], null> };

export const ORDER_STATUSES: readonly Schemas["OrderStatus"][] = [
  "pending",
  "confirmed",
  "processing",
  "shipped",
  "delivered",
  "cancelled",
  "returned",
];
export const PAYMENT_STATUSES: readonly Schemas["PaymentStatus"][] = [
  "unpaid",
  "authorized",
  "paid",
  "partially_refunded",
  "refunded",
  "failed",
  "expired",
];
export const PAYMENT_METHODS: readonly Schemas["MethodKind"][] = [
  "stripe",
  "payu",
  "tatrapay",
  "paypal",
  "besteron",
  "gopay",
  "bank_transfer",
  "cod",
  "fake",
];
const MAX_VALUES = 50;
export const VIEWS = ["all", "to_ship", "unpaid", "exception"] as const;

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

function isDay(v: string): boolean {
  const at = /^\d{4}-\d{2}-\d{2}$/.test(v) ? new Date(`${v}T00:00:00Z`) : undefined;
  return !!at && !Number.isNaN(at.getTime()) && at.toISOString().startsWith(v);
}

export function orderFilter(params: Record<string, string | string[] | undefined>): OrderFilter {
  const text = (key: string, valid: (v: string) => boolean) => {
    const v = params[key];
    return typeof v === "string" && valid(v) ? v : undefined;
  };
  const several = (key: string, valid: (v: string) => boolean) => {
    const found = new Set([params[key] ?? []].flat().filter(valid));
    return found.size ? [...found].slice(0, MAX_VALUES) : undefined;
  };
  const known = <T extends string>(key: string, values: readonly T[]) =>
    several(key, (v) => values.some((value) => value === v)) as T[] | undefined;
  const minor = (key: string) => {
    const v = text(key, (s) => /^\d{1,15}$/.test(s));
    return v === undefined ? undefined : Number(v);
  };
  const [total_min, total_max] = [minor("total_min"), minor("total_max")];
  const bounded = total_min !== undefined || total_max !== undefined;
  const currency = bounded ? CURRENCIES.find((c) => c === params.currency) : undefined;
  const view = VIEWS.find((v) => v !== "all" && params[v] === "true");
  return Object.fromEntries(
    Object.entries({
      q: text("q", Boolean),
      customer_id: text("customer_id", (v) => UUID.test(v)),
      ...(view && { [view]: true }),
      status: known("status", ORDER_STATUSES),
      placed_from: text("placed_from", isDay),
      placed_to: text("placed_to", isDay),
      market_id: several("market_id", (v) => UUID.test(v)),
      payment_status: known("payment_status", PAYMENT_STATUSES),
      payment_method: known("payment_method", PAYMENT_METHODS),
      ...(currency && { currency, total_min, total_max }),
    }).filter(([, v]) => v !== undefined),
  );
}

export function rangeText(from: string | undefined, to: string | undefined): string | undefined {
  if (from && to) return from === to ? from : `${from} – ${to}`;
  if (from) return t("orders.filter.fromValue", { value: from });
  return to && t("orders.filter.toValue", { value: to });
}
