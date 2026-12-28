import type { Schemas } from "./api.ts";
import { ApiError } from "./authed-fetch.ts";
import { type DraftLine, validQuantity } from "./new-order.ts";

type Line = Pick<Schemas["OrderLineView"], "id" | "quantity" | "variant_id">;
type Changes = Required<Schemas["ItemChanges"]>;

export interface ItemsDraft {
  typed: Record<string, string | undefined>;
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

export function byProduct(
  lines: readonly Line[],
  changes: Changes | undefined,
): { rows: string[]; changes: Changes }[] {
  const products = new Map<string, { rows: string[]; changes: Changes }>();
  const of = (product: string, row: string) => {
    const found = products.get(product) ?? { rows: [], changes: { lines: [], add: [] } };
    products.set(product, found);
    found.rows.push(row);
    return found.changes;
  };
  for (const line of changes?.lines ?? []) {
    const id = line.order_line_id;
    of(lines.find((l) => l.id === id)?.variant_id ?? id, id).lines.push(line);
  }
  for (const line of changes?.add ?? []) of(line.variant_id, line.variant_id).add.push(line);
  return [...products.values()];
}

const itemRefusals = [
  "out_of_stock",
  "insufficient_stock",
  "unknown_variant",
  "already_refunded",
] as const;
const refusals = [
  ...itemRefusals,
  "last_item",
  "nothing_to_change",
  "order_changed",
  "order_cancelled",
  "order_shipped",
  "order_refunded",
  "payment_on_its_way",
  "cash_collected",
  "label_exists",
  "invoice_pending",
  "refund_pending",
  "payment_exception",
  "payment_window_closed",
  "payment_in_progress",
  "shipping_unavailable",
  "currency_changed",
  "vat_country_changed",
  "charge_not_supported",
  "too_many_lines",
  "iban_required",
  "invalid_iban",
  "insufficient_role",
  "change_waiting",
  "refund_part_failed",
  "bank_account_missing",
  "change_ended",
] as const;
export type Refusal = (typeof refusals)[number];

export const refusalOf = (error: unknown): Refusal | undefined =>
  error instanceof ApiError ? refusals.find((code) => code === error.code) : undefined;

const plainEverywhere: readonly Refusal[] = [
  "change_waiting",
  "refund_part_failed",
  "payment_in_progress",
  "change_ended",
];

export const plainRefusalOf = (error: unknown) => {
  const code = refusalOf(error);
  return code && plainEverywhere.includes(code) ? code : undefined;
};

export const itemRefusalOf = (error: unknown) =>
  itemRefusals.find((code) => code === refusalOf(error));

export const noAnswer = (error: unknown) =>
  !(error instanceof ApiError) || error.status >= 500 || error.code === "idempotency_in_progress";
