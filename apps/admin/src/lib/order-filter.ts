import type { Schemas } from "./api.ts";
import { type Filter, type Params, present, reader } from "./filter-params.ts";

export type OrderFilter = Filter<Schemas["OrderFilter"]>;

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
export const VIEWS = ["all", "to_ship", "unpaid", "exception"] as const;

export function orderFilter(params: Params): OrderFilter {
  const read = reader(params);
  const view = VIEWS.find((v) => v !== "all" && params[v] === "true");
  return present({
    q: read.text("q"),
    customer_id: read.id("customer_id"),
    ...(view && { [view]: true }),
    status: read.known("status", ORDER_STATUSES),
    placed_from: read.day("placed_from"),
    placed_to: read.day("placed_to"),
    market_id: read.ids("market_id"),
    payment_status: read.known("payment_status", PAYMENT_STATUSES),
    payment_method: read.known("payment_method", PAYMENT_METHODS),
    ...read.amount("total_min", "total_max"),
  });
}
