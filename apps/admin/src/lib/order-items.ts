import type { Schemas } from "./api.ts";
import { ApiError } from "./authed-fetch.ts";
import { type DraftLine, validQuantity } from "./new-order.ts";

type Line = Pick<Schemas["OrderLineView"], "id" | "quantity">;
type Changes = Required<Schemas["ItemChanges"]>;

export interface ItemsDraft {
  typed: Record<string, string>;
  added: DraftLine[];
}

export const validKept = (quantity: string) => quantity.trim() === "0" || validQuantity(quantity);

export function itemChanges(lines: readonly Line[], draft: ItemsDraft): Changes | undefined {
  const typed = lines.flatMap(({ id, quantity }) => {
    const text = draft.typed[id];
    return text === undefined ? [] : [{ id, quantity, text }];
  });
  if (!typed.every((l) => validKept(l.text))) return undefined;
  if (!draft.added.every((l) => validQuantity(l.quantity))) return undefined;
  return {
    lines: typed
      .filter((l) => Number(l.text) !== l.quantity)
      .map((l) => ({ order_line_id: l.id, quantity: Number(l.text) })),
    add: draft.added.map((l) => ({ variant_id: l.variant_id, quantity: Number(l.quantity) })),
  };
}

export const someChange = (changes: Changes | undefined): changes is Changes =>
  changes !== undefined && changes.lines.length + changes.add.length > 0;

export function additions(
  lines: readonly Line[],
  changes: Changes | undefined,
): { id: string; changes: Changes }[] {
  if (!changes) return [];
  const more = changes.lines.filter((c) =>
    lines.some((l) => l.id === c.order_line_id && c.quantity > l.quantity),
  );
  return [
    ...more.map((line) => ({ id: line.order_line_id, changes: { lines: [line], add: [] } })),
    ...changes.add.map((line) => ({ id: line.variant_id, changes: { lines: [], add: [line] } })),
  ];
}

const itemRefusals = ["out_of_stock", "insufficient_stock", "unknown_variant"] as const;
const refusals = [
  ...itemRefusals,
  "total_higher",
  "last_item",
  "already_refunded",
  "order_changed",
  "order_cancelled",
  "order_shipped",
  "order_refunded",
  "cash_collected",
  "label_exists",
  "invoice_pending",
  "refund_pending",
  "payment_exception",
  "payment_window_closed",
  "payment_in_progress",
  "shipping_unavailable",
  "currency_changed",
  "charge_not_supported",
  "too_many_lines",
  "iban_required",
  "invalid_iban",
  "insufficient_role",
] as const;
export type Refusal = (typeof refusals)[number];

export const refusalOf = (error: unknown): Refusal | undefined =>
  error instanceof ApiError ? refusals.find((code) => code === error.code) : undefined;

export const itemRefusalOf = (error: unknown) =>
  itemRefusals.find((code) => code === refusalOf(error));

export const noAnswer = (error: unknown) =>
  !(error instanceof ApiError) || error.status >= 500 || error.code === "idempotency_in_progress";
