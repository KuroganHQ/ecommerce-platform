import { describe, expect, it } from "vitest";
import type { Schemas } from "./api.ts";
import {
  archivedLines,
  archivedStatus,
  daysLeft,
  isErased,
  orderSteps,
  paymentState,
  refundReason,
  shippingState,
  timeline,
  withdrawalSteps,
} from "./orders.ts";

const facts = {
  status: "confirmed",
  payment_status: "paid",
  fulfillment_status: "unfulfilled",
  payment_method: "stripe",
} as const;

describe("payment state", () => {
  it("is orange only when the shop still waits for money it should have", () => {
    const state = (o: Partial<Parameters<typeof paymentState>[0]>) =>
      paymentState({ ...facts, ...o });
    expect(state({})).toEqual({ key: "paid", tone: "success" });
    expect(state({ payment_status: "unpaid", status: "pending" })).toEqual({
      key: "unpaid",
      tone: "warning",
    });
    expect(state({ payment_status: "failed", status: "pending" }).tone).toBe("error");
    expect(state({ payment_status: "unpaid", status: "cancelled" }).tone).toBe("neutral");
    expect(state({ payment_status: "refunded" }).tone).toBe("neutral");
  });
  it("cash on delivery is expected until the parcel is delivered", () => {
    const cod = { ...facts, payment_method: "cod", payment_status: "unpaid" } as const;
    expect(paymentState(cod)).toEqual({ key: "on_delivery", tone: "info" });
    expect(paymentState({ ...cod, status: "shipped" }).key).toBe("on_delivery");
    expect(paymentState({ ...cod, status: "delivered" })).toEqual({
      key: "unpaid",
      tone: "warning",
    });
    expect(paymentState({ ...cod, payment_status: "paid" }).key).toBe("paid");
  });
});

describe("shipping state", () => {
  it("names what happens with the parcel", () => {
    const state = (o: Partial<Parameters<typeof shippingState>[0]>) =>
      shippingState({ ...facts, ...o });
    expect(state({ status: "pending", payment_status: "unpaid" }).key).toBe("waiting");
    expect(state({})).toEqual({ key: "to_ship", tone: "warning" });
    expect(state({ status: "processing" })).toEqual({ key: "preparing", tone: "info" });
    expect(state({ status: "processing", fulfillment_status: "label_created" }).key).toBe(
      "label_created",
    );
    expect(state({ status: "shipped", fulfillment_status: "shipped" }).tone).toBe("info");
    expect(state({ status: "shipped" }).key).toBe("shipped");
    expect(state({ status: "delivered" }).tone).toBe("success");
    expect(state({ status: "returned", fulfillment_status: "delivered" }).key).toBe("returned");
    expect(state({ status: "cancelled" }).tone).toBe("neutral");
  });
  it("a refunded order is not to ship", () => {
    expect(shippingState({ ...facts, payment_status: "refunded" })).toEqual({
      key: "nothing",
      tone: "neutral",
    });
  });
});

const none: Schemas["OrderActions"] = {
  start_processing: false,
  create_label: false,
  cancel_label: false,
  ship: false,
  deliver: false,
  returned_to_sender: false,
  cancel: false,
  refund: false,
  edit_address: false,
};

const attempt = (over: Partial<Schemas["Attempt"]>): Schemas["Attempt"] => ({
  id: "a1",
  order_id: "o1",
  method: "stripe",
  status: "succeeded",
  amount_minor: 51_900,
  currency: "CZK",
  created_at: "2026-12-01T10:00:00Z",
  ...over,
});

describe("next step", () => {
  const steps = (
    status: Schemas["OrderStatus"],
    actions: Partial<Schemas["OrderActions"]>,
    attempts: Schemas["Attempt"][] = [],
    { admin = true, returning = false, payment = "paid" as Schemas["PaymentStatus"] } = {},
  ) =>
    orderSteps(
      {
        order: { status, payment: { status: payment } },
        actions: { ...none, ...actions },
        attempts,
        withdrawals: returning ? [{ id: "w1", status: "open", refund: "due" }] : [],
      },
      admin,
    );
  const cod = (cod_status: Schemas["CodStatus"], over: Partial<Schemas["Attempt"]> = {}) => [
    attempt({ method: "cod", status: "pending", cod_status, ...over }),
  ];

  it("follows the parcel and keeps the shortcut to the label", () => {
    expect(
      steps("confirmed", { start_processing: true, create_label: true, cancel: true }),
    ).toEqual({ next: "create_label", more: ["start_processing", "cancel"] });
    expect(steps("confirmed", { start_processing: true, cancel_label: true })).toEqual({
      next: "start_processing",
      more: ["cancel_label"],
    });
    expect(steps("processing", { create_label: true, cancel: true }).next).toBe("create_label");
    expect(steps("processing", { ship: true, cancel_label: true, cancel: true })).toEqual({
      next: "ship",
      more: ["cancel_label", "cancel"],
    });
    expect(steps("shipped", { deliver: true, returned_to_sender: true, refund: true })).toEqual({
      next: "deliver",
      more: ["returned_to_sender", "refund"],
    });
    expect(steps("delivered", { refund: true })).toEqual({ more: ["refund"] });
  });
  it("moves no parcel as the main step once everything is refunded", () => {
    expect(
      steps("processing", { ship: true, cancel_label: true }, [], { payment: "refunded" }),
    ).toEqual({ more: ["ship", "cancel_label"] });
    expect(steps("processing", { ship: true }, [], { payment: "partially_refunded" }).next).toBe(
      "ship",
    );
  });
  it("then follows the cash", () => {
    expect(steps("confirmed", { create_label: true }, cod("pending"))).toEqual({
      next: "create_label",
      cash: "collect",
      more: ["cod_deliver"],
    });
    expect(steps("shipped", { deliver: true }, cod("pending"))).toEqual({
      next: "deliver",
      cash: "collect",
      more: [],
    });
    expect(steps("delivered", {}, cod("delivered"))).toEqual({ next: "collect", more: [] });
    expect(steps("delivered", {}, cod("collected", { collector: "carrier" })).next).toBe("remit");
    expect(steps("delivered", {}, cod("collected", { collector: "merchant" }))).toEqual({
      more: [],
    });
    expect(steps("returned", {}, cod("delivered"))).toEqual({ cash: "collect", more: [] });
    expect(steps("cancelled", {}, cod("pending"))).toEqual({ more: [] });
  });
  it("leaves the main button to an active return, the cash stays with the payment", () => {
    expect(steps("shipped", { deliver: true }, cod("pending"), { returning: true })).toEqual({
      returning: "w1",
      cash: "collect",
      more: ["deliver"],
    });
    expect(steps("delivered", {}, cod("delivered"), { returning: true })).toEqual({
      returning: "w1",
      cash: "collect",
      more: [],
    });
  });
  it("offers staff only what their role may do", () => {
    const all = { refund: true, cancel: true, returned_to_sender: true, deliver: true };
    expect(steps("shipped", all, cod("pending"), { admin: false })).toEqual({
      next: "deliver",
      more: [],
    });
  });
});

describe("withdrawal step", () => {
  const back = "2026-12-22T10:00:00Z";
  const steps = (over: Partial<Parameters<typeof withdrawalSteps>[0]>, admin = true) =>
    withdrawalSteps({ status: "open", refund: "due", ...over }, admin);

  it("waits for the goods or a proof, then refunds", () => {
    expect(steps({})).toEqual({ next: "receive", more: ["proof"] });
    expect(steps({ return_proof_at: back })).toEqual({ next: "refund", more: ["receive"] });
    expect(steps({ goods_received_at: back })).toEqual({ next: "refund", more: [] });
    expect(steps({ status: "refunded", refund: "refunded", goods_received_at: back })).toEqual({
      more: [],
    });
  });
  it("staff still receive the goods when only a proof came", () => {
    expect(steps({ return_proof_at: back }, false)).toEqual({ next: "receive", more: [] });
    expect(steps({ goods_received_at: back }, false)).toEqual({ more: [] });
  });
  it("offers no refund the server would refuse", () => {
    for (const refund of ["not_paid", "already_refunded"] as const) {
      expect(steps({ refund, goods_received_at: back })).toEqual({ more: [] });
      expect(steps({ refund, return_proof_at: back }).next).toBe("receive");
    }
  });
});

it("days left count calendar days", () => {
  const now = new Date("2026-12-23T18:00:00");
  expect(daysLeft("2027-01-05T08:00:00", now)).toBe(13);
  expect(daysLeft("2026-12-23T23:00:00", now)).toBe(0);
  expect(daysLeft("2026-12-21T23:00:00", now)).toBe(-2);
});

describe("timeline", () => {
  const event = (kind: string, data: unknown = {}, at = "2026-12-01T10:00:00Z") => ({
    kind,
    data,
    actor: "system",
    at,
  });
  const order = { currency: "CZK" } as const;
  const keys = (events: Schemas["OrderEventView"][], attempts: Schemas["Attempt"][] = []) =>
    timeline({ order, events, attempts, transfers: [] }).map((e) => e.key);

  it("is newest first and says each thing once", () => {
    expect(
      keys([
        event("placed"),
        event("payment_succeeded", { method: "stripe", amount_minor: 51_900, attempt_id: "a1" }),
        event("payment_status_changed", { from: "unpaid", to: "paid", events: ["paid"] }),
        event("status_changed", { from: "pending", to: "confirmed" }),
        event("fulfillment_changed", { from: "unfulfilled", to: "label_created" }),
        event("label_created", { tracking_number: "Z1" }),
        event("status_changed", { from: "processing", to: "shipped" }),
      ]),
    ).toEqual(["shipped", "label_created", "confirmed", "payment_succeeded", "placed"]);
  });
  it("gives the reason once for a cancellation and a returned parcel", () => {
    expect(
      keys([
        event("status_changed", { from: "confirmed", to: "cancelled" }),
        event("cancelled_by_merchant", { reason: "Sold out" }),
      ]),
    ).toEqual(["cancelled_by_merchant"]);
    expect(
      keys([event("status_changed", { to: "returned" }), event("returned_to_sender")]),
    ).toEqual(["returned_to_sender"]);
    expect(keys([event("status_changed", { to: "cancelled" })])).toEqual(["cancelled"]);
  });
  it("names the payment, its amount and the provider's reference", () => {
    const [entry] = timeline({
      order,
      events: [
        event("payment_succeeded", { method: "stripe", amount_minor: 51_900, attempt_id: "a1" }),
      ],
      attempts: [attempt({ provider_ref: "pi_123" })],
      transfers: [],
    });
    expect(entry).toMatchObject({
      key: "payment_succeeded",
      method: "stripe",
      amount: { minor: 51_900, currency: "CZK" },
      detail: "pi_123",
      warning: false,
    });
  });
  it("cash on delivery is reported by its own events", () => {
    expect(
      keys([
        event("cod_collected", { amount_minor: 100 }),
        event("payment_succeeded", { method: "cod", amount_minor: 100 }),
      ]),
    ).toEqual(["cod_collected"]);
  });
  it("shows notes, warns about problems and never shows raw data", () => {
    const entries = timeline({
      order,
      events: [
        event("note", { note: "Call customer" }),
        event("invoice_delayed", null),
        event("carrier_exception", { carrier_status: "Address not found", state: "x" }),
        event("future_event", { nested: true }),
      ],
      attempts: [],
      transfers: [],
    });
    expect(entries.map((e) => [e.key, e.detail, e.warning])).toEqual([
      ["other", undefined, false],
      ["carrier_exception", "Address not found", true],
      ["invoice_delayed", undefined, true],
      ["note", "Call customer", false],
    ]);
  });
  it("names what a bank transfer really brought, and nothing when that is not known", () => {
    const paid = event("payment_succeeded", {
      method: "bank_transfer",
      amount_minor: 90_900,
      attempt_id: "a1",
    });
    const read = (transfers: Schemas["OrderTransfer"][]) =>
      timeline({ order, events: [paid], attempts: [], transfers })[0];
    expect(read([{ attempt_id: "a1", amount_minor: 80_900 }])).toMatchObject({
      key: "payment_succeeded",
      amount: { minor: 80_900 },
      expected: { minor: 90_900 },
    });
    expect(read([{ attempt_id: "a1", amount_minor: 90_900 }])?.expected).toBeUndefined();
    expect(read([])?.key).toBe("payment_received");
    expect(read([])?.amount).toBeUndefined();
  });
  it("shows the first payment while it is still awaited", () => {
    const placed = event("placed", { attempt_id: "a1" });
    const waiting = attempt({ method: "bank_transfer", status: "pending" });
    expect(keys([placed, event("legal_accepted")], [waiting])).toEqual([
      "legal_accepted",
      "payment_waiting",
      "placed",
    ]);
    expect(keys([placed], [attempt({ status: "succeeded" })])).toEqual(["placed"]);
    expect(keys([placed], [attempt({ method: "cod", status: "pending" })])).toEqual(["placed"]);
  });
  it("reads the server's own notes about returned payments", () => {
    const [entry] = timeline({
      order,
      events: [
        event("exception_resolved", {
          exception: "late_payment",
          note: "refunded 158000 (minor units) to the customer",
        }),
      ],
      attempts: [],
      transfers: [],
    });
    expect(entry).toMatchObject({ key: "exception_refunded", amount: { minor: 158_000 } });
    expect(entry?.detail).toBeUndefined();
  });
  it("shows the address before a change", () => {
    const [entry] = timeline({
      order,
      events: [
        event("address_changed", {
          from: { name: "Jana", street: "Dlouhá 1", postal_code: "110 00", city: "Praha" },
          to: { name: "Jana", street: "Krátká 2" },
        }),
      ],
      attempts: [],
      transfers: [],
    });
    expect(entry?.detail).toBe("Jana, Dlouhá 1, 110 00 Praha");
  });
});

it("archived lines keep what an old shop's file gave", () => {
  expect(
    archivedLines([
      { sku: "A", name: "Tričko", quantity: 2, unit_price_minor: 100 },
      { sku: "B", quantity: 1 },
      { name: "Mikina" },
      null,
    ]),
  ).toEqual([
    { name: "Tričko", quantity: 2 },
    { name: "B", quantity: 1 },
    { name: "Mikina", quantity: 1 },
  ]);
  expect(archivedLines(null)).toEqual([]);
});

it("known statuses of an old shop are read in any of its languages", () => {
  expect(archivedStatus("Vyřízeno")).toBe("data.statusDone");
  expect(archivedStatus(" vybavená ")).toBe("data.statusDone");
  expect(archivedStatus("STORNOVÁNO")).toBe("orderStatuses.cancelled");
  expect(archivedStatus("Odoslané")).toBe("orderStatuses.shipped");
  expect(archivedStatus("Vlastní stav 7")).toBeUndefined();
});

it("refund reasons written by the server are named, typed ones stay", () => {
  const reason = (text: string | null, withdrawal_id?: string) =>
    refundReason({ reason: text, withdrawal_id });
  expect(reason("late_payment refund")).toEqual({ key: "orders.refundOf.late_payment" });
  expect(reason("duplicate_payment refund")).toEqual({ key: "orders.refundOf.duplicate_payment" });
  expect(reason("withdrawal", "w1")).toEqual({ key: "orders.refundOf.withdrawal" });
  expect(reason("Damaged")).toEqual({ text: "Damaged" });
  expect(reason(null)).toBeUndefined();
});

it("an erased customer is recognised by the placeholder address", () => {
  expect(isErased("erased@erased.invalid")).toBe(true);
  expect(isErased("jana@example.test")).toBe(false);
});
