import type { Schemas } from "./api.ts";
import { type Filter, type Params, present, reader } from "./filter-params.ts";

export type TxFilter = Filter<Schemas["TxFilter"]>;
export type PaymentExceptionFilter = Filter<Schemas["PaymentExceptionFilter"]>;
export type WithdrawalFilter = Filter<Schemas["WithdrawalFilter"]>;
export type ArchivedOrderFilter = Filter<Schemas["ArchivedOrderFilter"]>;

export const TX_STATUSES: readonly Schemas["TxStatus"][] = [
  "matched",
  "unmatched",
  "partial",
  "overpaid",
  "dismissed",
];
export const TX_SOURCES: readonly Schemas["TxSource"][] = ["connection", "statement"];
export const PAYMENT_PROBLEMS: readonly Schemas["PaymentProblem"][] = [
  "unmatched",
  "partial",
  "overpaid",
  "late_payment",
  "duplicate_payment",
];
export const RETURN_STATES: readonly Schemas["ReturnState"][] = [
  "awaited",
  "to_refund",
  "nothing_to_refund",
  "refunded",
];

export function txFilter(params: Params): TxFilter {
  const read = reader(params);
  return present({
    q: read.text("q"),
    status: read.known("status", TX_STATUSES),
    source: read.known("source", TX_SOURCES),
    booked_from: read.day("booked_from"),
    booked_to: read.day("booked_to"),
    ...read.amount("amount_min", "amount_max"),
  });
}

export function paymentExceptionFilter(params: Params): PaymentExceptionFilter {
  const read = reader(params);
  return present({
    kind: read.known("kind", PAYMENT_PROBLEMS),
    from: read.day("from"),
    to: read.day("to"),
  });
}

export function withdrawalFilter(params: Params): WithdrawalFilter {
  const read = reader(params);
  const state = read.known("state", RETURN_STATES);
  return present({
    open: read.yesNo("open") === false || state?.includes("refunded") ? false : undefined,
    state,
    due_from: read.day("due_from"),
    due_to: read.day("due_to"),
    overdue: read.yesNo("overdue") || undefined,
  });
}

export function archivedOrderFilter(params: Params): ArchivedOrderFilter {
  const read = reader(params);
  return present({
    q: read.text("q"),
    placed_from: read.day("placed_from"),
    placed_to: read.day("placed_to"),
    ...read.amount("total_min", "total_max"),
  });
}
