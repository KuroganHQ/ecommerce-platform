import { flatten } from "@solid-primitives/i18n";
import { describe, expect, it } from "vitest";
import { cs } from "../i18n/cs.ts";
import { en } from "../i18n/en.ts";
import { sk } from "../i18n/sk.ts";
import type { Schemas } from "./api.ts";
import { type JourneyFacts, journey, nextAction } from "./order-journey.ts";

const now = new Date("2026-12-23T18:00:00");
const money = (amount_minor: number) => ({ amount_minor, currency: "CZK" as const, formatted: "" });
const problem = (to_return: number, on_its_way = 0, by_hand = false) => ({
  amount: money(500),
  to_return: money(to_return),
  on_its_way: money(on_its_way),
  by_hand,
});
const card: JourneyFacts = {
  email: "buyer@example.test",
  status: "confirmed",
  payment_status: "paid",
  payment_method: "stripe",
  fulfillment_status: "unfulfilled",
  carrier: "ppl",
  change_waits: false,
  refund_on_its_way: false,
  open_return: false,
  return_to_refund: false,
};
const cod: JourneyFacts = { ...card, payment_method: "cod", payment_status: "unpaid" };
const transfer: JourneyFacts = { ...card, payment_method: "bank_transfer" };
const pickup: JourneyFacts = { ...card, carrier: "personal_pickup" };

const waiting = { status: "pending", payment_status: "unpaid" } as const;
const packed = { status: "processing", fulfillment_status: "label_created" } as const;
const sent = { status: "shipped", fulfillment_status: "shipped" } as const;
const there = { status: "delivered", fulfillment_status: "delivered" } as const;

const drawn = (facts: JourneyFacts) => {
  const { steps, lines } = journey(facts, now);
  return {
    steps: steps?.map((step) => `${step.key} ${step.state}`).join(", "),
    lines: lines.map((line) => `${line.key} ${line.tone}`),
  };
};

describe("the way of an order", () => {
  it.each<[string, JourneyFacts, string, string]>([
    [
      "a card payment is awaited",
      { ...card, ...waiting },
      "paid now, packed ahead, shipped ahead, delivered ahead",
      "to_pay now",
    ],
    [
      "a bank transfer is awaited",
      { ...transfer, ...waiting },
      "paid now, packed ahead, shipped ahead, delivered ahead",
      "to_transfer now",
    ],
    [
      "the money is on its way",
      { ...card, status: "pending", payment_status: "authorized" },
      "paid now, packed ahead, shipped ahead, delivered ahead",
      "money_coming now",
    ],
    [
      "it is to be packed",
      card,
      "paid done, packed turn, shipped ahead, delivered ahead",
      "to_pack turn",
    ],
    [
      "somebody started to prepare it",
      { ...card, status: "processing" },
      "paid done, packed turn, shipped ahead, delivered ahead",
      "packing turn",
    ],
    [
      "somebody started to prepare a pickup",
      { ...pickup, status: "processing" },
      "paid done, packed turn, ready ahead, collected ahead",
      "preparing turn",
    ],
    [
      "the customer still pays for added goods",
      { ...card, change_waits: true },
      "paid done, packed now, shipped ahead, delivered ahead",
      "change_to_pay now",
    ],
    [
      "the label is ready",
      { ...card, ...packed },
      "paid done, packed done, shipped turn, delivered ahead",
      "to_hand_over turn",
    ],
    [
      "it is on its way",
      { ...card, ...sent },
      "paid done, packed done, shipped done, delivered now",
      "on_the_way now",
    ],
    [
      "it is delivered",
      { ...card, ...there },
      "paid done, packed done, shipped done, delivered done",
      "delivered done",
    ],
    [
      "cash on delivery starts with the accepted order",
      cod,
      "accepted done, packed turn, shipped ahead, paid ahead",
      "to_pack turn",
    ],
    [
      "the courier takes the cash",
      { ...cod, ...sent },
      "accepted done, packed done, shipped done, paid now",
      "on_the_way_cod now",
    ],
    [
      "the carrier reported the cash before the delivery",
      { ...cod, ...sent, payment_status: "paid" },
      "accepted done, packed done, shipped done, paid now",
      "on_the_way_paid now",
    ],
    [
      "the cash is not recorded yet",
      { ...cod, ...there },
      "accepted done, packed done, shipped done, paid turn",
      "cash_to_record turn",
    ],
    [
      "the cash is recorded",
      { ...cod, ...there, payment_status: "paid" },
      "accepted done, packed done, shipped done, paid done",
      "delivered_paid done",
    ],
    [
      "personal pickup is to be prepared",
      pickup,
      "paid done, packed turn, ready ahead, collected ahead",
      "to_prepare turn",
    ],
    [
      "personal pickup is packed",
      { ...pickup, ...packed },
      "paid done, packed done, ready turn, collected ahead",
      "to_announce turn",
    ],
    [
      "personal pickup waits for the customer",
      { ...pickup, ...sent },
      "paid done, packed done, ready done, collected now",
      "to_collect now",
    ],
    [
      "personal pickup is over",
      { ...pickup, ...there },
      "paid done, packed done, ready done, collected done",
      "collected done",
    ],
    [
      "the customer pays when picking up",
      { ...cod, ...sent, carrier: "personal_pickup" },
      "accepted done, packed done, ready done, paid now",
      "to_collect_cod now",
    ],
    [
      "picked up, the payment is not recorded yet",
      { ...cod, ...there, carrier: "personal_pickup" },
      "accepted done, packed done, ready done, paid turn",
      "cash_to_record_pickup turn",
    ],
    [
      "picked up and paid",
      { ...cod, ...there, carrier: "personal_pickup", payment_status: "paid" },
      "accepted done, packed done, ready done, paid done",
      "collected_paid done",
    ],
  ])("%s", (_, facts, steps, line) => {
    expect(drawn(facts)).toEqual({ steps, lines: [line] });
  });

  it.each<[string, JourneyFacts, string[]]>([
    [
      "the payment failed",
      { ...card, ...waiting, payment_status: "failed" },
      ["pay_failed problem"],
    ],
    [
      "the time to pay is over",
      { ...card, ...waiting, payment_status: "expired" },
      ["pay_late now"],
    ],
    [
      "cancelled before a payment",
      { ...card, ...waiting, status: "cancelled" },
      ["cancelled closed"],
    ],
    [
      "cancelled because nobody paid",
      { ...card, status: "cancelled", payment_status: "expired" },
      ["cancelled_late closed"],
    ],
    [
      "cancelled, the money is with the shop",
      { ...card, status: "cancelled" },
      ["cancelled_owes turn"],
    ],
    [
      "cancelled, the refund is on its way",
      { ...card, status: "cancelled", refund_on_its_way: true },
      ["cancelled_refunding now"],
    ],
    [
      "cancelled and refunded",
      { ...card, status: "cancelled", payment_status: "refunded" },
      ["cancelled_refunded closed"],
    ],
    [
      "came back, the money is with the shop",
      { ...card, status: "returned" },
      ["returned_owes turn"],
    ],
    [
      "came back, the refund is on its way",
      { ...card, status: "returned", refund_on_its_way: true },
      ["returned_refunding now"],
    ],
    ["cash on delivery came back unpaid", { ...cod, status: "returned" }, ["returned closed"]],
    [
      "came back and refunded",
      { ...card, status: "returned", payment_status: "refunded" },
      ["returned_refunded closed"],
    ],
    [
      "came back, a part is refunded",
      { ...card, status: "returned", payment_status: "partially_refunded" },
      ["returned closed", "part_refunded closed"],
    ],
    [
      "refunded before it was sent",
      { ...card, payment_status: "refunded" },
      ["refunded_unsent closed"],
    ],
    [
      "refunded after the delivery",
      { ...card, ...there, payment_status: "refunded" },
      ["refunded closed"],
    ],
    [
      "a part is refunded and the rest is to be packed",
      { ...card, payment_status: "partially_refunded" },
      ["to_pack turn", "part_refunded closed"],
    ],
    [
      "paid twice and still to be packed",
      { ...card, exception_money: problem(500) },
      ["to_pack turn", "problem_to_return turn"],
    ],
    [
      "paid after it was cancelled",
      { ...card, status: "cancelled", exception_money: problem(500, 0, true) },
      ["problem_to_return turn", "cancelled closed"],
    ],
    [
      "the extra money is on its way back",
      { ...card, ...there, exception_money: problem(0, 500) },
      ["problem_on_its_way now", "delivered done"],
    ],
    [
      "the extra money is back",
      { ...card, ...there, exception_money: problem(0) },
      ["delivered done", "problem_returned closed"],
    ],
    [
      "the customer sends goods back",
      { ...card, ...there, open_return: true, return_due_at: "2026-12-30T10:00:00" },
      ["return_waiting now", "delivered done"],
    ],
    [
      "the goods are back",
      { ...card, ...there, open_return: true, return_to_refund: true },
      ["return_to_refund turn", "delivered done"],
    ],
    [
      "the refund of a return is late",
      { ...card, ...there, open_return: true, return_due_at: "2026-12-21T10:00:00" },
      ["return_late problem", "delivered done"],
    ],
    [
      "a return nobody has to refund",
      { ...card, ...there, open_return: true, return_due_at: null },
      ["return_waiting now", "delivered done"],
    ],
    [
      "everything came back and waits for its refund",
      { ...card, status: "returned", open_return: true, return_to_refund: true },
      ["return_to_refund turn", "returned closed"],
    ],
    [
      "the customer's details are removed",
      { ...card, ...there, email: "erased@erased.invalid" },
      ["delivered done", "erased closed"],
    ],
  ])("has no steps, only words: %s", (_, facts, lines) => {
    expect(drawn(facts)).toEqual({ steps: undefined, lines });
  });

  it("carries the amount and the days its sentence names", () => {
    const [first] = journey({ ...card, ...there, exception_money: problem(500) }, now).lines;
    expect(first.amount?.amount_minor).toBe(500);
    const late = { ...card, open_return: true, return_due_at: "2026-12-21T10:00:00" };
    expect(journey(late, now).lines[0].days).toBe(2);
  });
});

describe("every state an order can be stored in", () => {
  const all = [card, cod, transfer, pickup, { ...cod, carrier: "personal_pickup" as const }]
    .flatMap((o) =>
      (
        [
          "pending",
          "confirmed",
          "processing",
          "shipped",
          "delivered",
          "cancelled",
          "returned",
        ] as const
      ).map((status) => ({ ...o, status })),
    )
    .flatMap((o) =>
      (
        [
          "unpaid",
          "authorized",
          "paid",
          "partially_refunded",
          "refunded",
          "failed",
          "expired",
        ] as const
      ).map((payment_status) => ({ ...o, payment_status })),
    )
    .flatMap((o) =>
      (["unfulfilled", "label_created", "shipped", "delivered", "returned"] as const).map(
        (fulfillment_status) => ({ ...o, fulfillment_status }),
      ),
    );

  it("is yellow for every order the shop has to send, and for no other one before it is sent", () => {
    for (const o of all.filter((o) => ["pending", "confirmed", "processing"].includes(o.status))) {
      const to_ship = o.status !== "pending" && o.payment_status !== "refunded";
      const turn = journey(o, now).lines.some((line) => line.tone === "turn");
      expect([o.status, o.payment_status, o.fulfillment_status, turn]).toEqual([
        o.status,
        o.payment_status,
        o.fulfillment_status,
        to_ship,
      ]);
    }
  });

  it("has four steps or none, and a sentence and step names in every language", () => {
    const texts = [en, cs, sk].map((dictionary) => flatten(dictionary) as Record<string, unknown>);
    for (const o of all) {
      const { steps, lines } = journey(o, now);
      expect(steps?.length ?? 4).toBe(4);
      const keys = [
        ...lines.map((line) => `journey.said.${line.key}`),
        ...(steps ?? []).map((step) => `journey.steps.${step.key}`),
      ];
      for (const text of texts) for (const key of keys) expect(text[key], key).toBeTypeOf("string");
    }
  });
});

describe("what the main button is for", () => {
  const none = {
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
  const next = (
    status: Schemas["OrderStatus"],
    may: Partial<Schemas["OrderActions"]>,
    carrier: Schemas["Carrier"] = "ppl",
    withdrawals: Parameters<typeof nextAction>[0]["withdrawals"] = [],
  ) =>
    nextAction(
      {
        order: { status, payment: { status: "paid" }, shipping: { carrier } },
        actions: { ...none, ...may },
        attempts: [],
        refunds: [],
        withdrawals,
      },
      true,
    );

  it.each<[Schemas["OrderStatus"], keyof Schemas["OrderActions"], string, string, boolean]>([
    ["confirmed", "create_label", "create_label", "prepare", true],
    ["processing", "ship", "ship", "announce", true],
    ["shipped", "deliver", "deliver", "hand_out", false],
    ["returned", "refund", "refund", "refund", true],
  ])("an order that is %s: %s", (status, action, sent, inPerson, turn) => {
    expect(next(status, { [action]: true })).toEqual({ key: sent, turn });
    expect(next(status, { [action]: true }, "personal_pickup")).toEqual({ key: inPerson, turn });
  });
  it("follows an open return first", () => {
    const back = { id: "w1", status: "open", refund: "due" } as const;
    const goods = { ...back, goods_received_at: "2026-12-22T10:00:00Z" };
    expect(next("delivered", {}, "ppl", [back])).toEqual({ key: "receive", turn: false });
    expect(next("delivered", {}, "ppl", [goods])).toEqual({ key: "refund_return", turn: true });
  });
  it("is missing when there is nothing to do", () => {
    expect(next("delivered", { refund: true })).toBeUndefined();
  });
  it("has words in every language", () => {
    const keys = ["create_label", "prepare", "start_processing", "ship", "announce", "deliver"];
    keys.push("hand_out", "collect", "remit", "refund", "receive", "refund_return");
    for (const { journey } of [en, cs, sk])
      for (const texts of [journey.next, journey.nextHint])
        expect(Object.keys(texts)).toEqual(keys);
  });
});
