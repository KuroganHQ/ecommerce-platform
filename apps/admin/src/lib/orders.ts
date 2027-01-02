import type { Tone } from "@platform/ui";
import type { TextKey } from "../i18n/index.ts";
import { shopDay } from "./analytics.ts";
import { ApiError, type Schemas } from "./api.ts";
import type { Refusal } from "./order-items.ts";

type Facts = Pick<Schemas["OrderSummary"], "status" | "payment_status" | "payment_method">;

const paymentTones: Record<Schemas["PaymentStatus"], Tone> = {
  unpaid: "warning",
  authorized: "info",
  paid: "success",
  partially_refunded: "neutral",
  refunded: "neutral",
  failed: "error",
  expired: "neutral",
};

export function paymentState(o: Facts): {
  key: Schemas["PaymentStatus"] | "on_delivery";
  tone: Tone;
} {
  if (o.payment_status === "unpaid") {
    if (o.status === "cancelled" || o.status === "returned")
      return { key: "unpaid", tone: "neutral" };
    if (o.payment_method === "cod" && o.status !== "delivered")
      return { key: "on_delivery", tone: "info" };
  }
  return { key: o.payment_status, tone: paymentTones[o.payment_status] };
}

export function waitsFor({
  status,
  payment,
}: Pick<Schemas["OrderView"], "status" | "payment">): [TextKey, string] | undefined {
  const { at_bank, checking_until, expires_at } = payment;
  if (at_bank?.expected_until) return ["orders.moneyUntil", at_bank.expected_until];
  if (checking_until) return ["orders.checkingUntil", checking_until];
  return status === "pending" && expires_at ? ["orders.payUntil", expires_at] : undefined;
}

const parcelSteps = ["create_label", "ship", "deliver", "start_processing"] as const;
export type CashStep = "collect" | "remit";
export type MainStep = (typeof parcelSteps)[number] | CashStep | "refund";
export type OrderStep = MainStep | "cod_deliver" | "cancel_label" | "returned_to_sender" | "cancel";

const handoverSteps = [
  "create_label",
  "cancel_label",
  "ship",
  "deliver",
  "cod_deliver",
  "returned_to_sender",
] as const;
const handoverStates = ["label_created", "shipped", "delivered"] as const;
const handoverEvents = [
  "label_created",
  "label_cancelled",
  "shipped",
  "delivered",
  "cod_delivered",
  "returned_to_sender",
] as const;

export const inPerson = (carrier: Schemas["Carrier"]) => carrier === "personal_pickup";

export function stepKey(step: OrderStep, carrier: Schemas["Carrier"]) {
  const own = inPerson(carrier) && handoverSteps.find((s) => s === step);
  return own ? (`handover.steps.${own}` as const) : (`orders.steps.${step}` as const);
}

export function shipmentKey(status: Schemas["ShipmentStatus"], carrier: Schemas["Carrier"]) {
  const own = inPerson(carrier) && handoverStates.find((s) => s === status);
  return own ? (`handover.states.${own}` as const) : (`fulfillment.states.${status}` as const);
}

export function eventKey(event: EntryKey, carrier: Schemas["Carrier"]) {
  const own = inPerson(carrier) && handoverEvents.find((e) => e === event);
  return own ? (`handover.events.${own}` as const) : (`orderEvents.${event}` as const);
}

export function refusalKey(code: Refusal, carrier: Schemas["Carrier"]) {
  return code === "order_shipped" && inPerson(carrier)
    ? (`handover.refused.${code}` as const)
    : (`orderItems.refused.${code}` as const);
}

export const owesMoney = (status: Schemas["OrderStatus"], payment: Schemas["PaymentStatus"]) =>
  (status === "returned" || status === "cancelled") &&
  (payment === "paid" || payment === "partially_refunded");

export function orderSteps(
  data: {
    order: { status: Schemas["OrderStatus"]; payment: { status: Schemas["PaymentStatus"] } };
    actions: Schemas["OrderActions"];
    attempts: readonly Schemas["Attempt"][];
    withdrawals: readonly (Returned & { id: string })[];
    refunds: readonly Pick<Schemas["RefundView"], "status" | "owed">[];
    exception_money?: Schemas["ExceptionMoney"] | null;
  },
  admin: boolean,
): { returning?: string; next?: MainStep; cash?: CashStep; more: Exclude<OrderStep, CashStep>[] } {
  const { actions, order } = data;
  const returns = data.withdrawals.filter((w) => withdrawalSteps(w, admin).next);
  const open = returns.find((w) => w.status === "open");
  const parcel = parcelSteps.filter((step) => actions[step]);
  const cod =
    admin && order.status !== "cancelled"
      ? data.attempts.findLast((a) => a.method === "cod")
      : undefined;
  const cash = ((): CashStep | undefined => {
    if (cod?.cod_status === "pending" || cod?.cod_status === "delivered") return "collect";
    return cod?.cod_status === "collected" && cod.collector === "carrier" ? "remit" : undefined;
  })();
  const cashDue = order.status === "shipped" || order.status === "delivered" ? cash : undefined;
  const settled = open !== undefined || order.payment.status === "refunded";
  const refundDue =
    admin &&
    actions.refund &&
    owesMoney(order.status, order.payment.status) &&
    !data.exception_money &&
    data.refunds.every((refund) => refund.status !== "pending" && !refund.owed);
  const next = settled ? undefined : (parcel[0] ?? cashDue ?? (refundDue ? "refund" : undefined));
  const returning = (open ?? (next ? undefined : returns[0]))?.id;
  const onTheWay = ["confirmed", "processing", "shipped"].includes(order.status);
  const more: Exclude<OrderStep, CashStep>[] = parcel.filter((step) => step !== next);
  if (actions.cancel_label) more.push("cancel_label");
  if (cod?.cod_status === "pending" && onTheWay && !actions.deliver) more.push("cod_deliver");
  if (admin && actions.returned_to_sender) more.push("returned_to_sender");
  if (admin && actions.refund && next !== "refund") more.push("refund");
  if (admin && actions.cancel) more.push("cancel");
  return { returning, next, cash: cash === next ? undefined : cash, more };
}

type Returned = Pick<
  Schemas["Withdrawal"],
  "status" | "refund" | "goods_received_at" | "return_proof_at"
>;
export type WithdrawalStep = "receive" | "proof" | "refund";

export function withdrawalSteps(
  w: Returned,
  admin: boolean,
): { next?: WithdrawalStep; more: WithdrawalStep[] } {
  const received = Boolean(w.goods_received_at);
  const proven = Boolean(w.return_proof_at);
  if (admin && w.refund === "due" && (received || proven))
    return { next: "refund", more: received ? [] : ["receive"] };
  if (received) return { more: [] };
  return { next: "receive", more: w.status === "open" && !proven ? ["proof"] : [] };
}

export function daysLeft(iso: string, now = new Date()): number {
  return (Date.parse(shopDay(iso)) - Date.parse(shopDay(now))) / 86_400_000;
}

export const daysLate = (iso: string, now = new Date()) => Math.max(0, -daysLeft(iso, now));

export const returnTone = (facts: { overdue: boolean; to_refund: boolean }): Tone =>
  facts.overdue ? "error" : facts.to_refund ? "turn" : "neutral";

export function archivedLines(lines: unknown): { name: string; quantity: number }[] {
  if (!Array.isArray(lines)) return [];
  return lines.flatMap((line: unknown) => {
    if (typeof line !== "object" || line === null) return [];
    const name: unknown = Reflect.get(line, "name") ?? Reflect.get(line, "sku");
    const quantity: unknown = Reflect.get(line, "quantity");
    return typeof name === "string"
      ? [{ name, quantity: typeof quantity === "number" ? quantity : 1 }]
      : [];
  });
}

export interface ArchivedDetails {
  number?: string;
  shipping?: { name: string; amount_minor?: number };
  payment?: { name: string; amount_minor?: number };
  discount_minor?: number;
  tax_minor?: number;
  refunds?: { amount_minor: number; reason?: string | null }[];
  billing?: ArchivedAddress;
  delivery?: ArchivedAddress;
  note?: string;
}

export interface ArchivedAddress {
  name?: string | null;
  company?: string | null;
  street?: string | null;
  city?: string | null;
  postal_code?: string | null;
  country?: string | null;
}

/** What only an order that came with a move has. */
export const archivedDetails = (details: unknown): ArchivedDetails =>
  typeof details === "object" && details !== null ? (details as ArchivedDetails) : {};

export const archivedAddress = (a: ArchivedAddress): string =>
  [a.name, a.company, a.street, [a.postal_code, a.city].filter(Boolean).join(" "), a.country]
    .filter(Boolean)
    .join(", ");

const doneWords = ["vyrizen", "vybaven", "dokoncen", "complete", "done", "finished", "fulfilled"];
const statusWords: [Schemas["OrderStatus"], string[]][] = [
  ["delivered", ["doruc", "deliver"]],
  ["shipped", ["odesl", "odosl", "expedov", "shipped", "sent"]],
  ["cancelled", ["storn", "zrus", "cancel"]],
  ["returned", ["vrac", "vrat", "return"]],
  ["processing", ["zpracov", "spracov", "spracuv", "processing"]],
  ["pending", ["nova", "nove", "new", "pending", "ceka"]],
];

export function archivedStatus(label: string): TextKey | undefined {
  const word = label.normalize("NFD").replace(/\p{M}/gu, "").trim().toLowerCase();
  if (doneWords.some((start) => word.startsWith(start))) return "data.statusDone";
  const known = statusWords.find(([, starts]) => starts.some((start) => word.startsWith(start)));
  return known && `orderStatuses.${known[0]}`;
}

export function refundAction(
  refund: Pick<Schemas["RefundView"], "status" | "owed">,
): "check" | "retry" | undefined {
  if (refund.status === "pending") return "check";
  return refund.owed ? "retry" : undefined;
}

export function refundReason(
  refund: Pick<Schemas["RefundView"], "reason" | "withdrawal_id">,
): { key: TextKey } | { text: string } | undefined {
  if (refund.withdrawal_id) return { key: "orders.refundOf.withdrawal" };
  if (refund.reason === "late_payment refund") return { key: "orders.refundOf.late_payment" };
  if (refund.reason === "duplicate_payment refund")
    return { key: "orders.refundOf.duplicate_payment" };
  return refund.reason ? { text: refund.reason } : undefined;
}

export type ProblemState = "to_return" | "by_hand" | "on_its_way" | "returned";

export function problemState(money: Schemas["ExceptionMoney"]): ProblemState {
  if (money.to_return.amount_minor > 0) return money.by_hand ? "by_hand" : "to_return";
  return money.on_its_way.amount_minor > 0 ? "on_its_way" : "returned";
}

export function acceptEffect(
  tx: Pick<
    Schemas["BankTransaction"],
    "amount_minor" | "expected_minor" | "received_minor" | "order_status"
  >,
): { key: "short" | "over" | "full" | "to_return"; minor: number } {
  const pays = tx.order_status === "pending" || tx.received_minor > 0;
  if (tx.order_status === "cancelled" || !pays) return { key: "to_return", minor: tx.amount_minor };
  const gap = tx.received_minor + tx.amount_minor - (tx.expected_minor ?? 0);
  return { key: gap < 0 ? "short" : gap > 0 ? "over" : "full", minor: Math.abs(gap) };
}

export function cancelledOutcome(
  tx: Pick<Schemas["BankTransaction"], "amount_minor">,
  order: Pick<Schemas["OrderSummary"], "payment_status" | "total">,
): "to_return" | "decide" | "paid" {
  if (tx.amount_minor !== order.total.amount_minor) return "decide";
  return ["paid", "partially_refunded", "refunded"].includes(order.payment_status)
    ? "paid"
    : "to_return";
}

export const cameTooLate = (
  data: { order: Pick<Schemas["OrderView"], "exception">; attempts: readonly Schemas["Attempt"][] },
  attempt: Schemas["Attempt"] | undefined,
) =>
  data.order.exception === "late_payment" &&
  (Boolean(attempt?.edit_id) || !data.attempts.some((a) => a.edit_id));

export function transferGap(came: number, expected: number) {
  if (came === expected) return undefined;
  const key = came < expected ? "orders.shortAccepted" : "orders.overAccepted";
  return { key, minor: Math.abs(came - expected) } as const;
}

export const isErased = (email: string) => email === "erased@erased.invalid";

export function companyNumbers(company: Schemas["Company"]) {
  const { country } = company;
  const numbers = [
    [country === "CZ" || country === "SK" ? "ico" : "registration", company.registration_number],
    ["dic", company.tax_number],
    [country === "SK" ? "sk_vat" : country === "CZ" ? "cz_vat" : "vat", company.vat_number],
  ] as const;
  return numbers.flatMap(([name, value]) =>
    value ? [{ key: `orders.companyNumbers.${name}` as const, value }] : [],
  );
}

export const vatReasonKey = (reason: Schemas["VatReason"]): TextKey | undefined =>
  reason === "private_buyer" ? undefined : `orders.vatReasons.${reason}`;

const entryKeys = [
  "placed",
  "payment_waiting",
  "payment_received",
  "legal_accepted",
  "terms_sent",
  "confirmed",
  "processing",
  "shipped",
  "delivered",
  "cancelled",
  "returned",
  "payment_attempt_created",
  "payment_succeeded",
  "payment_failed",
  "payment_authorized",
  "payment_held",
  "payment_held_unconfirmed",
  "payment_held_currency",
  "payment_expired",
  "payment_reminder_sent",
  "refund_reversed",
  "refunded",
  "label_created",
  "label_cancelled",
  "carrier_exception",
  "returned_to_sender",
  "invoice_issued",
  "invoice_delayed",
  "credit_note_issued",
  "address_changed",
  "items_changed",
  "withdrawal_declared",
  "withdrawal_goods_received",
  "withdrawal_proof_received",
  "cancelled_by_merchant",
  "late_payment",
  "duplicate_payment",
  "exception_resolved",
  "exception_refunded",
  "change_waiting",
  "change_paid",
  "change_expired",
  "change_dropped",
  "late_change_payment",
  "cod_delivered",
  "cod_collected",
  "cod_remitted",
  "cash_rounding",
  "note",
  "other",
] as const;
type EntryKey = (typeof entryKeys)[number];

/** PayPal's reasons to hold a payment that a merchant can remove. */
const heldFor: Record<string, EntryKey> = {
  UNILATERAL: "payment_held_unconfirmed",
  RECEIVING_PREFERENCE_MANDATES_MANUAL_ACTION: "payment_held_currency",
};

const warnings: readonly EntryKey[] = [
  "payment_held",
  "payment_held_unconfirmed",
  "payment_held_currency",
  "payment_failed",
  "refund_reversed",
  "carrier_exception",
  "invoice_delayed",
  "late_payment",
  "late_change_payment",
  "duplicate_payment",
];

export interface Piece {
  name: string;
  quantity: number;
}

export const nameOf = (item: { name: string; options_label: string }) =>
  [item.name, item.options_label].filter(Boolean).join(", ");

export const pieces = (items: readonly Schemas["ChangedItem"][]): Piece[] =>
  items.map((item) => ({ name: nameOf(item), quantity: item.quantity }));

export interface ItemsChange {
  added: Piece[];
  removed: Piece[];
  before: Piece[];
  after: Piece[];
  from: number;
  to: number;
}

const read = (of: unknown, name: string): unknown =>
  typeof of === "object" && of !== null ? Reflect.get(of, name) : undefined;

function itemsChange(totals: unknown, items: unknown = totals): ItemsChange | undefined {
  const [from, to] = [read(totals, "old_total_minor"), read(totals, "new_total_minor")];
  if (typeof from !== "number" || typeof to !== "number") return undefined;
  const list = (name: string) => {
    const stored = read(items, name);
    return Array.isArray(stored) ? pieces(stored) : [];
  };
  return {
    added: list("added"),
    removed: list("removed"),
    before: list("before"),
    after: list("after"),
    from,
    to,
  };
}

export interface TimelineEntry {
  key: EntryKey;
  at: string;
  actor: string;
  actorKey?: string | null;
  warning: boolean;
  method?: Schemas["MethodKind"];
  paidWith?: string | null;
  amount?: number;
  gap?: ReturnType<typeof transferGap>;
  transfers?: readonly Schemas["BookedTransfer"][];
  number?: string;
  detail?: string;
  change?: ItemsChange;
}

const ways = ["card", "apple_pay", "google_pay", "blik", "p24"] as const;

export function paidBy(method: Schemas["MethodKind"], paidWith: string | null | undefined) {
  const way = ways.find((w) => w === paidWith);
  return way ? (`paymentWays.${way}` as const) : (`paymentKinds.${method}` as const);
}

const methods: readonly Schemas["MethodKind"][] = [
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

export function timeline(data: {
  order: Pick<Schemas["OrderView"], "exception">;
  events: readonly Schemas["OrderEventView"][];
  attempts: readonly Schemas["Attempt"][];
  transfers: readonly Schemas["AttemptTransfers"][];
}): TimelineEntry[] {
  const has = (kind: string) => data.events.some((e) => e.kind === kind);
  const asked = (edit: unknown) =>
    edit === undefined
      ? undefined
      : data.events.find((e) => e.kind === "change_waiting" && read(e.data, "edit_id") === edit);
  const lateFor = (event: Schemas["OrderEventView"]) => {
    const earlier = data.events.slice(0, data.events.indexOf(event));
    const cancelled = earlier.some(
      (e) => e.kind === "status_changed" && read(e.data, "to") === "cancelled",
    );
    const ended = earlier.some((e) => e.kind === "change_expired" || e.kind === "change_dropped");
    return ended && !cancelled ? "late_change_payment" : "late_payment";
  };
  const entry = (event: Schemas["OrderEventView"]): TimelineEntry | TimelineEntry[] | undefined => {
    const field = (name: string, of: unknown = event.data) => read(of, name);
    const text = (name: string, of?: unknown) => {
      const value = field(name, of);
      return typeof value === "string" && value ? value : undefined;
    };
    const make = (key: EntryKey, more: Partial<TimelineEntry> = {}): TimelineEntry => ({
      key,
      at: event.at,
      actor: event.actor,
      actorKey: event.actor_key,
      warning: warnings.includes(key),
      ...more,
    });
    const minor = field("amount_minor");
    const amount = typeof minor === "number" ? minor : undefined;
    const method = methods.find((m) => m === field("method"));
    switch (event.kind) {
      case "placed": {
        const first = data.attempts.find((a) => a.id === field("attempt_id"));
        if (first?.status !== "pending" || first.method === "cod") return make("placed");
        return [
          make("placed"),
          make("payment_waiting", {
            method: first.method,
            amount: first.amount_minor,
          }),
        ];
      }
      case "status_changed": {
        const to = text("to");
        if (to === "cancelled" && has("cancelled_by_merchant")) return undefined;
        if (to === "returned" && has("returned_to_sender")) return undefined;
        return make(entryKeys.find((key) => key === to) ?? "other");
      }
      case "payment_status_changed": {
        const events = field("events");
        if (Array.isArray(events) && events.includes("refund_reversed"))
          return make("refund_reversed");
        if (text("to") === "authorized") return make("payment_authorized");
        return text("to") === "expired" ? make("payment_expired") : undefined;
      }
      case "fulfillment_changed":
      case "payment_window_closed":
        return undefined;
      case "payment_attempt_created":
        return make("payment_attempt_created", { method });
      case "payment_held":
        return make(heldFor[text("reason") ?? ""] ?? "payment_held");
      case "payment_succeeded":
      case "payment_failed": {
        if (method === "cod") return undefined;
        if (method === "bank_transfer" && event.kind === "payment_succeeded") {
          const came = data.transfers.find((tx) => tx.attempt_id === field("attempt_id"));
          if (!came) return make("payment_received", { method });
          const [only, second] = came.transfers;
          return make(second ? "payment_received" : "payment_succeeded", {
            method,
            amount: second ? undefined : only?.amount_minor,
            transfers: came.transfers,
            gap:
              amount &&
              !cameTooLate(
                data,
                data.attempts.find((a) => a.id === field("attempt_id")),
              )
                ? transferGap(came.amount_minor, amount)
                : undefined,
          });
        }
        const attempt = data.attempts.find((a) => a.id === field("attempt_id"));
        return make(event.kind, {
          method,
          amount,
          paidWith: attempt?.paid_with,
          detail: attempt?.provider_ref ?? undefined,
        });
      }
      case "refunded":
      case "cod_collected":
        return make(event.kind, { amount });
      case "cod_remitted":
        return make("cod_remitted", { amount, detail: text("note") });
      case "cash_rounding": {
        const total = field("total_minor");
        return make("cash_rounding", {
          amount: typeof total === "number" ? total : undefined,
        });
      }
      case "exception":
        return make(
          text("exception") === "duplicate_payment" ? "duplicate_payment" : lateFor(event),
        );
      case "items_changed":
        return make(asked(field("edit_id")) ? "change_paid" : "items_changed", {
          change: itemsChange(event.data),
        });
      case "change_waiting":
      case "change_expired":
      case "change_dropped":
        return make(event.kind, {
          change: itemsChange(event.data, asked(field("edit_id"))?.data),
        });
      case "exception_resolved": {
        const returned = text("note")?.match(/^refunded (\d+) \(minor units\) to the customer$/);
        if (!returned) return make("exception_resolved", { detail: text("note") });
        return make("exception_refunded", {
          amount: Number(returned[1]),
        });
      }
      case "note":
        return make("note", { detail: text("note") });
      case "cancelled_by_merchant":
        return make("cancelled_by_merchant", { detail: text("reason") });
      case "carrier_exception":
        return make("carrier_exception", { detail: text("carrier_status") });
      case "label_created":
        return make("label_created", { detail: text("tracking_number") });
      case "invoice_issued":
      case "credit_note_issued":
        return make(event.kind, { number: text("number") });
      case "address_changed": {
        const from = field("from");
        const town = [text("postal_code", from), text("city", from)].filter(Boolean).join(" ");
        const before = [text("name", from), text("street", from), town].filter(Boolean).join(", ");
        return make("address_changed", { detail: before || undefined });
      }
      default:
        return make(entryKeys.find((key) => key === event.kind) ?? "other");
    }
  };
  return data.events
    .flatMap(entry)
    .filter((e) => e !== undefined)
    .reverse();
}

export const labelProblems = [
  "sender_address_missing",
  "label_in_progress",
  "label_cancelled",
  "label_not_loaded",
  "label_lost_at_carrier",
  "parcel_left_at_carrier",
  "parcel_keeps_cash",
  "parcel_address_refused",
  "recipient_refused",
  "client_number_refused",
  "carrier_too_busy",
  "carrier_login_refused",
  "carrier_refused",
  "cod_currency_refused",
  "cod_over_limit",
  "pickup_point_closed",
  "point_takes_no_payment",
  "points_not_allowed",
  "paid_label_left_at_carrier",
  "cancelled_label_maybe_paid",
  "cancelled_label_still_valid",
  "cancelled_label_at_post",
  "parcel_maybe_sent",
  "post_recipient_refused",
  "post_sender_refused",
  "cod_not_in_contract",
  "dpd_name_refused",
  "dpd_street_refused",
  "dpd_city_refused",
  "dpd_postcode_refused",
  "dpd_recipient_refused",
  "carrier_state_unknown",
  "polish_phone_needed",
  "polish_postcode_needed",
  "carrier_contract_missing",
  "carrier_payment_due",
  "carrier_bank_account_missing",
  "parcel_too_heavy",
  "parcel_too_valuable",
] as const;

type Noted = Pick<
  Schemas["ShipmentView"],
  "carrier" | "status" | "carrier_status" | "carrier_ref" | "blocks_new_label"
>;

const problemNoted = (code: string, field: string | null | undefined) =>
  new ApiError(0, code, undefined, field ?? undefined);

const isDpd = (carrier: string) => carrier.startsWith("dpd_cz_");
const isBalikovna = (carrier: string) => carrier === "balikovna_point";

export const lockOf = (carrier: string) => {
  if (isDpd(carrier)) return "cancelled_label_still_valid";
  return isBalikovna(carrier) ? "cancelled_label_at_post" : "cancelled_label_maybe_paid";
};

export const LOOKED_AT = {
  cancelled_label_still_valid: "fulfillment.dpdLabelDestroyed",
  cancelled_label_at_post: "fulfillment.postParcelCancelled",
  cancelled_label_maybe_paid: "fulfillment.lookedAtInPost",
} as const;

export const labelTask = (shipment: Noted) => {
  const [code = "", ...value] = (shipment.carrier_status ?? "").split(":");
  const task = problemNoted(code, value.join(":") || shipment.carrier_ref);
  const createAgain = ["label_not_loaded", "carrier_state_unknown", "parcel_maybe_sent"].includes(
    code,
  );
  if (labelProblemOf(task) && !(createAgain && shipment.status !== "creating")) return task;
  return shipment.blocks_new_label
    ? problemNoted(lockOf(shipment.carrier), shipment.carrier_ref)
    : undefined;
};

const notesOfOurs: string[] = [...labelProblems, "parcel_taken_back", "parcel_confirmed_by_staff"];

export const carrierWords = ({ carrier_status }: Pick<Noted, "carrier_status">) =>
  carrier_status && !notesOfOurs.includes(carrier_status.split(":")[0] ?? "")
    ? carrier_status
    : undefined;

export function labelCashAdvice(
  data: {
    order: Pick<Schemas["OrderView"], "status">;
    label_cash?: Schemas["LabelCash"] | null;
  },
  saving: boolean,
): TextKey {
  if (data.order.status === "shipped") return "orders.labelCash.left";
  if (!data.label_cash?.cash) return "orders.labelCash.check";
  return saving ? "orders.labelCash.afterSaving" : "orders.labelCash.replace";
}

export const labelProblemOf = (error: unknown) =>
  error instanceof ApiError ? labelProblems.find((code) => code === error.code) : undefined;

export const PARCEL_SIZES = ["A", "B", "C"] as const;
export type ParcelSize = (typeof PARCEL_SIZES)[number];

type LiveLabel = Pick<Schemas["ShipmentView"], "carrier" | "status" | "carrier_ref">;

export function lastingLabel(shipments: LiveLabel[]) {
  const label = shipments.find(
    (s) =>
      (isDpd(s.carrier) || isBalikovna(s.carrier)) &&
      ["creating", "label_created"].includes(s.status),
  );
  if (!label?.carrier_ref) return undefined;
  const words = isDpd(label.carrier)
    ? ("fulfillment.dpdLabelStays" as const)
    : ("fulfillment.postParcelStays" as const);
  return { parcel: label.carrier_ref, words };
}

export function paidLabel(shipments: LiveLabel[]) {
  const label = shipments.find(
    (s) => s.carrier.startsWith("inpost_") && ["creating", "label_created"].includes(s.status),
  );
  return label?.carrier_ref
    ? { parcel: label.carrier_ref, certain: label.status === "label_created" }
    : undefined;
}
