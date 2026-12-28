import { flatten } from "@solid-primitives/i18n";
import { describe, expect, it, vi } from "vitest";
import { cs } from "../i18n/cs.ts";
import { en } from "../i18n/en.ts";
import { sk } from "../i18n/sk.ts";
import type { Schemas } from "./api.ts";
import {
  acceptEffect,
  archivedLines,
  archivedStatus,
  cancelledOutcome,
  carrierWords,
  companyNumbers,
  daysLeft,
  isErased,
  labelCashAdvice,
  labelProblems,
  labelTask,
  lastingLabel,
  orderSteps,
  paidBy,
  paidLabel,
  paymentState,
  problemState,
  refundAction,
  refundReason,
  refusalKey,
  shipmentKey,
  stepKey,
  timeline,
  transferGap,
  vatReasonKey,
  waitsFor,
  withdrawalSteps,
} from "./orders.ts";

it("has a text in every language for each problem with a label", () => {
  for (const dictionary of [en, cs, sk])
    expect(Object.keys(dictionary.errors)).toEqual(expect.arrayContaining([...labelProblems]));
});

it("keeps on the shipment what staff have to do, but asks for no label after a cancellation", () => {
  const task = (status: Schemas["ShipmentStatus"], carrier_status: string | null) =>
    labelTask({
      carrier: "inpost_address",
      status,
      carrier_status,
      carrier_ref: "7001",
      blocks_new_label: false,
    });
  expect(task("creating", "label_not_loaded")).toMatchObject({ code: "label_not_loaded" });
  expect(task("cancelled", "label_not_loaded")).toBeUndefined();
  expect(task("creating", "carrier_state_unknown")).toMatchObject({
    code: "carrier_state_unknown",
  });
  expect(task("cancelled", "carrier_state_unknown")).toBeUndefined();
  const paid = { code: "cancelled_label_maybe_paid", field: "7001" };
  expect(task("cancelled", "cancelled_label_maybe_paid")).toMatchObject(paid);
  const left = { code: "parcel_left_at_carrier", field: "7001" };
  expect(task("cancelled", "parcel_left_at_carrier")).toMatchObject(left);
  const limit = { code: "cod_over_limit", field: "60\u00a0000 CZK" };
  expect(task("cancelled", "cod_over_limit:60\u00a0000 CZK")).toMatchObject(limit);
  for (const words of ["5 Doručeno", "GLS: no delivery to AT", null])
    expect(task("shipped", words)).toBeUndefined();
});

it("keeps saying that a cancelled label may be paid, whatever is noted, and hides its own codes", () => {
  const blocked = (carrier_status: string | null, carrier: Schemas["Carrier"] = "inpost_address") =>
    labelTask({
      carrier,
      status: "cancelled",
      carrier_status,
      carrier_ref: "7001",
      blocks_new_label: true,
    });
  const maybe = { code: "cancelled_label_maybe_paid", field: "7001" };
  for (const noted of [null, "carrier_state_unknown", "Label printed"])
    expect(blocked(noted)).toMatchObject(maybe);
  const valid = { code: "cancelled_label_still_valid", field: "7001" };
  for (const noted of [null, "cancelled_label_still_valid", "Label printed"])
    expect(blocked(noted, "dpd_cz_address")).toMatchObject(valid);
  const atPost = { code: "cancelled_label_at_post", field: "7001" };
  for (const noted of [null, "parcel_maybe_sent", "label_not_loaded"])
    expect(blocked(noted, "balikovna_point")).toMatchObject(atPost);
  const paid = "paid_label_left_at_carrier";
  expect(blocked(paid)).toMatchObject({ code: paid });
  const limit = "cod_over_limit:5\u00a0000 PLN";
  for (const carrier_status of [
    "parcel_taken_back",
    "parcel_confirmed_by_staff",
    paid,
    limit,
    null,
  ])
    expect(carrierWords({ carrier_status })).toBeUndefined();
  expect(carrierWords({ carrier_status: "On the way" })).toBe("On the way");
});

it("knows a label its carrier cannot cancel until it is cancelled or gone", () => {
  const label = (
    status: Schemas["ShipmentStatus"],
    carrier: Schemas["Carrier"] = "dpd_cz_address",
  ) => lastingLabel([{ carrier, status, carrier_ref: "7" }]);
  const dpd = { parcel: "7", words: "fulfillment.dpdLabelStays" };
  expect([label("creating"), label("label_created")]).toEqual([dpd, dpd]);
  const post = { parcel: "7", words: "fulfillment.postParcelStays" };
  expect(label("creating", "balikovna_point")).toEqual(post);
  for (const over of ["shipped", "cancelled"] as const) expect(label(over)).toBeUndefined();
  expect(label("label_created", "inpost_address")).toBeUndefined();
});

it("tells a label that is paid from one that may be", () => {
  const label = (status: "creating" | "label_created" | "cancelled", carrier_ref: string | null) =>
    paidLabel([{ carrier: "inpost_address", status, carrier_ref }]);
  expect(label("label_created", "7")).toEqual({ parcel: "7", certain: true });
  expect(label("creating", "7")).toEqual({ parcel: "7", certain: false });
  expect(label("creating", null)).toBeUndefined();
  expect(label("cancelled", "7")).toBeUndefined();
  expect(
    paidLabel([{ carrier: "ppl", status: "label_created", carrier_ref: "7" }]),
  ).toBeUndefined();
});

it("tells staff what to do about cash the courier would collect twice", () => {
  const cash = { amount_minor: 35_700, currency: "CZK", formatted: "" } as const;
  const advice = (status: Schemas["OrderStatus"], known: boolean, saving = false) =>
    labelCashAdvice(
      { order: { status }, label_cash: { cash: known ? cash : null, too_much: true } },
      saving,
    );
  expect(advice("processing", true, true)).toBe("orders.labelCash.afterSaving");
  expect(advice("processing", true)).toBe("orders.labelCash.replace");
  expect(advice("processing", false)).toBe("orders.labelCash.check");
  expect(advice("shipped", true)).toBe("orders.labelCash.left");
});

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
    {
      admin = true,
      returning = false,
      payment = "paid" as Schemas["PaymentStatus"],
      refunds = [] as Pick<Schemas["RefundView"], "status" | "owed">[],
      problem = undefined as Schemas["ExceptionMoney"] | undefined,
    } = {},
  ) =>
    orderSteps(
      {
        order: { status, payment: { status: payment } },
        actions: { ...none, ...actions },
        attempts,
        withdrawals: returning ? [{ id: "w1", status: "open", refund: "due" }] : [],
        refunds,
        exception_money: problem,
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
  it("refunds a closed order whose money is still with the shop", () => {
    const refund = { refund: true };
    expect(steps("cancelled", refund)).toEqual({ next: "refund", more: [] });
    expect(steps("returned", refund)).toEqual({ next: "refund", more: [] });
    const left = { more: ["refund"] };
    for (const status of ["returned", "cancelled"] as const)
      expect(steps(status, refund, [], { payment: "partially_refunded" })).toEqual({
        next: "refund",
        more: [],
      });
    for (const last of [
      { status: "pending", owed: false },
      { status: "failed", owed: true },
    ])
      expect(steps("cancelled", refund, [], { refunds: [last] })).toEqual(left);
    const paidAgain = [
      { status: "failed", owed: false },
      { status: "succeeded", owed: false },
    ];
    expect(
      steps("returned", refund, [], { payment: "partially_refunded", refunds: paidAgain }),
    ).toEqual({ next: "refund", more: [] });
    const amount = { amount_minor: 500, currency: "CZK", formatted: "" } as const;
    const problem = { amount, to_return: amount, on_its_way: amount, by_hand: false };
    expect(steps("cancelled", refund, [], { problem })).toEqual(left);
    expect(steps("cancelled", refund, [], { admin: false })).toEqual({ more: [] });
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
    for (const refund of ["not_paid", "already_refunded", "nothing_left"] as const) {
      expect(steps({ refund, goods_received_at: back })).toEqual({ more: [] });
      expect(steps({ refund, return_proof_at: back }).next).toBe("receive");
    }
  });
});

it("counts the days to a deadline on the shop's clock, whatever zone the browser is in", () => {
  const now = new Date("2026-12-23T18:00:00+01:00");
  expect(daysLeft("2027-01-05T08:00:00+01:00", now)).toBe(13);
  expect(daysLeft("2026-12-23T23:00:00+01:00", now)).toBe(0);
  expect(daysLeft("2026-12-21T23:00:00+01:00", now)).toBe(-2);
  for (const zone of ["UTC", "Europe/Prague", "Pacific/Auckland"]) {
    vi.stubEnv("TZ", zone);
    const due = "2027-01-11T22:59:59.999Z";
    expect(daysLeft(due, new Date("2026-12-27T23:30:00Z")), zone).toBe(14);
    expect(daysLeft(due, new Date("2027-01-11T22:30:00Z")), zone).toBe(0);
    const inSummer = "2026-04-12T21:59:59.999Z";
    expect(daysLeft(inSummer, new Date("2026-03-28T23:30:00Z")), zone).toBe(14);
    const inWinter = "2026-11-08T22:59:59.999Z";
    expect(daysLeft(inWinter, new Date("2026-10-24T22:30:00Z")), zone).toBe(14);
  }
  vi.unstubAllEnvs();
});

describe("payment problem", () => {
  const money = (minor: number) => ({
    amount_minor: minor,
    currency: "CZK" as const,
    formatted: String(minor),
  });
  const state = (to_return: number, on_its_way: number, by_hand = false) =>
    problemState({
      amount: money(1580),
      to_return: money(to_return),
      on_its_way: money(on_its_way),
      by_hand,
    });
  it("money is returned only once the card processor confirmed it", () => {
    expect(state(1580, 0)).toBe("to_return");
    expect(state(580, 1000)).toBe("to_return");
    expect(state(0, 1580)).toBe("on_its_way");
    expect(state(0, 0)).toBe("returned");
  });
  it("a transfer of another amount goes back by hand", () => {
    expect(state(800, 0, true)).toBe("by_hand");
    expect(state(0, 0, true)).toBe("returned");
  });
});

describe("accepting a transfer", () => {
  const transfer = {
    amount_minor: 80_000,
    expected_minor: 158_000,
    received_minor: 0,
    order_status: "pending",
  } as const;
  it("names what the shop gives up or keeps", () => {
    expect(acceptEffect(transfer)).toEqual({ key: "short", minor: 78_000 });
    expect(acceptEffect({ ...transfer, amount_minor: 225_500 })).toEqual({
      key: "over",
      minor: 67_500,
    });
  });
  it("counts what other transfers already brought", () => {
    const second = { ...transfer, received_minor: 78_000, order_status: "confirmed" } as const;
    expect(acceptEffect(second)).toEqual({ key: "full", minor: 0 });
    expect(acceptEffect({ ...second, received_minor: 70_000 })).toEqual({
      key: "short",
      minor: 8_000,
    });
  });
  it("cannot pay an order that is cancelled or paid another way", () => {
    for (const order_status of ["cancelled", "confirmed"] as const)
      expect(acceptEffect({ ...transfer, order_status })).toEqual({
        key: "to_return",
        minor: 80_000,
      });
  });
});

describe("assigning a transfer to a cancelled order", () => {
  const order = (payment_status: Schemas["PaymentStatus"]) => ({
    payment_status,
    total: { amount_minor: 158_000, currency: "CZK" as const, formatted: "" },
  });
  it("is recorded to be returned only when the amount matches and nothing was paid", () => {
    const whole = { amount_minor: 158_000 };
    expect(cancelledOutcome(whole, order("expired"))).toBe("to_return");
    expect(cancelledOutcome(whole, order("paid"))).toBe("paid");
    expect(cancelledOutcome({ amount_minor: 80_000 }, order("expired"))).toBe("decide");
  });
});

describe("refund action", () => {
  it("only a failed refund that is still owed is tried again, a pending one is asked about", () => {
    expect(refundAction({ status: "pending", owed: false })).toBe("check");
    expect(refundAction({ status: "failed", owed: true })).toBe("retry");
    expect(refundAction({ status: "failed", owed: false })).toBeUndefined();
    expect(refundAction({ status: "succeeded", owed: false })).toBeUndefined();
  });
});

describe("accepted difference", () => {
  it("is named as a shortfall or an overpayment", () => {
    expect(transferGap(148_000, 158_000)).toEqual({ key: "orders.shortAccepted", minor: 10_000 });
    expect(transferGap(168_000, 158_000)).toEqual({ key: "orders.overAccepted", minor: 10_000 });
    expect(transferGap(158_000, 158_000)).toBeUndefined();
  });
});

describe("timeline", () => {
  const event = (kind: string, data: unknown = {}, at = "2026-12-01T10:00:00Z") => ({
    kind,
    data,
    actor: "system",
    at,
  });
  const order = {};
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
  it("says why PayPal holds a payment when the merchant can do something", () => {
    const held = (reason: string | null) => keys([event("payment_held", { reason })])[0];
    expect(held("UNILATERAL")).toBe("payment_held_unconfirmed");
    expect(held("RECEIVING_PREFERENCE_MANDATES_MANUAL_ACTION")).toBe("payment_held_currency");
    expect(held("PENDING_REVIEW")).toBe("payment_held");
    expect(held(null)).toBe("payment_held");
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
      attempts: [attempt({ provider_ref: "pi_123", paid_with: "blik" })],
      transfers: [],
    });
    expect(entry).toMatchObject({
      key: "payment_succeeded",
      method: "stripe",
      paidWith: "blik",
      amount: 51_900,
      detail: "pi_123",
      warning: false,
    });
  });
  it("names the way a customer paid, or the method when it is not known", () => {
    expect(paidBy("stripe", "p24")).toBe("paymentWays.p24");
    expect(paidBy("stripe", "a_new_one")).toBe("paymentKinds.stripe");
    expect(paidBy("stripe", null)).toBe("paymentKinds.stripe");
    expect(paidBy("bank_transfer", undefined)).toBe("paymentKinds.bank_transfer");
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
    const came = (...amounts: number[]): Schemas["AttemptTransfers"][] => [
      {
        attempt_id: "a1",
        amount_minor: amounts.reduce((sum, minor) => sum + minor, 0),
        transfers: amounts.map((amount_minor, i) => ({
          booked_on: `2026-09-0${i + 1}`,
          amount_minor,
        })),
      },
    ];
    const read = (transfers: Schemas["AttemptTransfers"][], exception?: string) =>
      timeline({ order: { ...order, exception }, events: [paid], attempts: [], transfers })[0];
    expect(read(came(80_900))).toMatchObject({
      key: "payment_succeeded",
      amount: 80_900,
      gap: { key: "orders.shortAccepted", minor: 10_000 },
      transfers: [{ booked_on: "2026-09-01", amount_minor: 80_900 }],
    });
    expect(read(came(90_900))?.gap).toBeUndefined();
    expect(read([])?.key).toBe("payment_received");
    expect(read([])?.amount).toBeUndefined();

    const both = read(came(80_000, 10_900));
    expect(both).toMatchObject({
      key: "payment_received",
      transfers: [
        { booked_on: "2026-09-01", amount_minor: 80_000 },
        { booked_on: "2026-09-02", amount_minor: 10_900 },
      ],
    });
    expect([both?.amount, both?.gap]).toEqual([undefined, undefined]);
    expect(read(came(80_900), "late_payment")?.gap).toBeUndefined();
  });
  it("shows the first payment while it is still awaited", () => {
    const placed = event("placed", { attempt_id: "a1" });
    const waiting = attempt({ method: "bank_transfer", status: "pending" });
    expect(keys([placed, event("legal_accepted")], [waiting])).toEqual([
      "legal_accepted",
      "payment_waiting",
      "placed",
    ]);
    expect(keys([placed, event("terms_sent")], [])).toEqual(["terms_sent", "placed"]);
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
    expect(entry).toMatchObject({ key: "exception_refunded", amount: 158_000 });
    expect(entry?.detail).toBeUndefined();
  });
  const piece = (name: string, quantity = 1, options_label = "") => ({
    sku: name,
    name,
    options_label,
    quantity,
    total: { amount_minor: 1, currency: "CZK", formatted: "" },
  });
  const [shirt, cap] = [piece("Shirt", 2), piece("Cap", 1, "Blue")];
  const shown = (name: string, quantity: number) => ({ name, quantity });
  const summary = {
    edit_id: "e1",
    added: [cap],
    removed: [],
    before: [shirt],
    after: [shirt, cap],
    old_total_minor: 20_000,
    new_total_minor: 35_000,
    currency: "CZK",
  };
  const totals = { edit_id: "e1", old_total_minor: 20_000, new_total_minor: 35_000 };

  it("lists the items and totals before and after a change", () => {
    const [entry] = timeline({
      order,
      events: [event("items_changed", summary)],
      attempts: [],
      transfers: [],
    });
    expect(entry).toMatchObject({ key: "items_changed", warning: false });
    expect(entry?.change).toEqual({
      added: [shown("Cap, Blue", 1)],
      removed: [],
      before: [shown("Shirt", 2)],
      after: [shown("Shirt", 2), shown("Cap, Blue", 1)],
      from: 20_000,
      to: 35_000,
    });
  });
  it("shows a change from before the lists were stored with what it has", () => {
    const { before: _before, after: _after, edit_id: _edit, ...old } = summary;
    const read = (data: unknown) =>
      timeline({
        order,
        events: [event("items_changed", data)],
        attempts: [],
        transfers: [],
      })[0]?.change;
    expect(read(old)).toEqual({
      added: [shown("Cap, Blue", 1)],
      removed: [],
      before: [],
      after: [],
      from: 20_000,
      to: 35_000,
    });
    expect(read(null)).toBeUndefined();
    expect(read({})).toBeUndefined();
  });
  it("says how a change that waited for money ended, each with its own items", () => {
    const next = { ...summary, edit_id: "e2", added: [shirt] };
    const entries = timeline({
      order,
      events: [
        event("change_waiting", summary),
        event("change_expired", totals),
        event("change_waiting", next),
        event("change_dropped", { ...totals, edit_id: "e2" }),
        event("change_waiting", { ...summary, edit_id: "e3" }),
        event("items_changed", { ...summary, edit_id: "e3" }),
        event("items_changed", { ...summary, edit_id: "e4" }),
      ],
      attempts: [],
      transfers: [],
    });
    expect(entries.map((e) => [e.key, e.change?.added[0]?.name])).toEqual([
      ["items_changed", "Cap, Blue"],
      ["change_paid", "Cap, Blue"],
      ["change_waiting", "Cap, Blue"],
      ["change_dropped", "Shirt"],
      ["change_waiting", "Shirt"],
      ["change_expired", "Cap, Blue"],
      ["change_waiting", "Cap, Blue"],
    ]);
  });
  it("money for a change that ended did not come after a cancelled order", () => {
    const late = event("exception", { exception: "late_payment" });
    const ended = [event("change_waiting", summary), event("change_expired", totals)];
    expect(keys([...ended, late])[0]).toBe("late_change_payment");
    expect(keys([event("status_changed", { to: "cancelled" }), late])[0]).toBe("late_payment");
    expect(keys([...ended, event("status_changed", { to: "cancelled" }), late])[0]).toBe(
      "late_payment",
    );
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

describe("company order", () => {
  it("names the numbers as the country of the buyer does and leaves out missing ones", () => {
    const named = (c: Omit<Schemas["Company"], "name">) =>
      companyNumbers({ name: "Vzor", ...c }).map(({ key, value }) => [flatten(sk)[key], value]);
    expect(
      named({
        country: "SK",
        registration_number: "50123456",
        tax_number: "2120123456",
        vat_number: "SK2120123451",
      }),
    ).toEqual([
      ["IČO", "50123456"],
      ["DIČ", "2120123456"],
      ["IČ DPH", "SK2120123451"],
    ]);
    expect(
      named({
        country: "CZ",
        registration_number: "12345671",
        tax_number: null,
        vat_number: "CZ12345671",
      }),
    ).toEqual([
      ["IČO", "12345671"],
      ["DIČ", "CZ12345671"],
    ]);
    expect(named({ country: "CZ", registration_number: "12345671" })).toEqual([
      ["IČO", "12345671"],
    ]);
    expect(
      named({ country: "DE", registration_number: "HRB1234", vat_number: "DE123456789" }),
    ).toEqual([
      ["Registračné číslo", "HRB1234"],
      ["VAT ID", "DE123456789"],
    ]);
  });

  it("says for every reason whether VAT was charged, and nothing to a private buyer", () => {
    const charged: Record<Schemas["VatReason"], boolean | undefined> = {
      private_buyer: undefined,
      seller_not_vat_payer: false,
      no_vat_number: true,
      domestic_number: true,
      domestic_delivery: true,
      personal_pickup: true,
      delivery_country_unconfirmed: true,
      vat_number_invalid: true,
      vies_unavailable: true,
      vat_number_confirmed: false,
    };
    const says = (text: string | undefined) =>
      text && !/^(No VAT was|DPH se neúčtovala|DPH sa neúčtovala)/.test(text);
    for (const dictionary of [en, cs, sk]) {
      const texts = flatten(dictionary);
      const said = Object.keys(charged).map((reason) => {
        const key = vatReasonKey(reason as Schemas["VatReason"]);
        return [reason, says(key && texts[key])];
      });
      expect(Object.fromEntries(said)).toEqual(charged);
    }
  });

  it("does not say that the country of a pickup point is unknown when it is another one", () => {
    const key = vatReasonKey("delivery_country_unconfirmed");
    expect([en, cs, sk].map((dictionary) => key && flatten(dictionary)[key])).toEqual([
      "VAT was charged because the carrier did not confirm that the pickup point is in the country of delivery.",
      "DPH se účtovala, protože dopravce nepotvrdil, že výdejní místo je v zemi doručení.",
      "DPH sa účtovala, pretože dopravca nepotvrdil, že výdajné miesto je v krajine doručenia.",
    ]);
  });
});

describe("what an unpaid order waits for", () => {
  const expires_at = "2026-12-26T10:00:00Z";
  const payment = { expires_at } as Schemas["PaymentView"];
  const atBank = (more: object) => ({ ...payment, at_bank: { accepted: false, ...more } });

  it("is cancelled at the deadline, or asked about after it", () => {
    expect(waitsFor({ status: "pending", payment })).toEqual(["orders.payUntil", expires_at]);
    expect(waitsFor({ status: "confirmed", payment })).toBeUndefined();
    const checking_until = "2026-12-27T10:00:00Z";
    expect(waitsFor({ status: "pending", payment: { ...payment, checking_until } })).toEqual([
      "orders.checkingUntil",
      checking_until,
    ]);
    expect(waitsFor({ status: "pending", payment: atBank({}) })).toEqual([
      "orders.payUntil",
      expires_at,
    ]);
  });

  it("waits longer for money the bank has accepted, before and after the deadline", () => {
    const expected_until = "2027-01-01T10:00:00Z";
    const accepted = atBank({ accepted: true, expected_until });
    for (const checking_until of [undefined, expected_until])
      expect(waitsFor({ status: "pending", payment: { ...accepted, checking_until } })).toEqual([
        "orders.moneyUntil",
        expected_until,
      ]);
  });
});

describe("goods handed over in person", () => {
  const said = flatten(en);
  it.each([
    ["create_label", "Mark as packed", "Create label"],
    ["cancel_label", "Mark as not packed", "Cancel label"],
    ["ship", "Mark as ready for pickup", "Mark as shipped"],
    ["deliver", "Mark as handed over", "Mark as delivered"],
    ["cod_deliver", "Mark as handed over", "Mark as delivered"],
    ["returned_to_sender", "The customer did not come", "Parcel came back"],
    ["refund", "Refund", "Refund"],
  ] as const)("%s", (step, inPerson, sent) => {
    expect(said[stepKey(step, "personal_pickup")]).toBe(inPerson);
    expect(said[stepKey(step, "packeta_pickup")]).toBe(sent);
    expect(said[stepKey(step, "gls_point")]).toBe(sent);
  });
  it.each([
    ["label_created", "Packed", "Label created"],
    ["shipped", "Ready for pickup", "Shipped"],
    ["delivered", "Handed over", "Delivered"],
    ["cancelled", "Cancelled", "Cancelled"],
  ] as const)("a shipment that is %s", (status, inPerson, sent) => {
    expect(said[shipmentKey(status, "personal_pickup")]).toBe(inPerson);
    expect(said[shipmentKey(status, "packeta_pickup")]).toBe(sent);
  });
  it.each([
    [
      "order_shipped",
      "The goods are ready for pickup or already handed over.",
      "The parcel has already left.",
    ],
    ["order_cancelled", "The order is cancelled.", "The order is cancelled."],
  ] as const)("items locked by %s", (code, inPerson, sent) => {
    expect(said[refusalKey(code, "personal_pickup")]).toBe(inPerson);
    expect(said[refusalKey(code, "packeta_pickup")]).toBe(sent);
    expect(said[refusalKey(code, "gls_point")]).toBe(sent);
  });
});
