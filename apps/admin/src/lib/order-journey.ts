import type { Schemas } from "./api.ts";
import {
  daysLate,
  isErased,
  type MainStep,
  orderSteps,
  owesMoney,
  problemState,
  withdrawalSteps,
} from "./orders.ts";

export type JourneyTone = "problem" | "turn" | "now" | "done" | "closed";
type StepTone = "turn" | "now" | "done";
export type StepState = StepTone | "ahead";
type StepKey = "paid" | "accepted" | "packed" | "shipped" | "ready" | "delivered" | "collected";

const states = {
  to_pay: { at: 0, tone: "now" },
  to_transfer: { at: 0, tone: "now" },
  money_coming: { at: 0, tone: "now" },
  to_pack: { at: 1, tone: "turn" },
  packing: { at: 1, tone: "turn" },
  to_prepare: { at: 1, tone: "turn" },
  preparing: { at: 1, tone: "turn" },
  change_to_pay: { at: 1, tone: "now" },
  to_hand_over: { at: 2, tone: "turn" },
  to_announce: { at: 2, tone: "turn" },
  on_the_way: { at: 3, tone: "now" },
  on_the_way_cod: { at: 3, tone: "now" },
  on_the_way_paid: { at: 3, tone: "now" },
  to_collect: { at: 3, tone: "now" },
  to_collect_cod: { at: 3, tone: "now" },
  cash_to_record: { at: 3, tone: "turn" },
  cash_to_record_pickup: { at: 3, tone: "turn" },
  delivered: { at: 4, tone: "done" },
  delivered_paid: { at: 4, tone: "done" },
  collected: { at: 4, tone: "done" },
  collected_paid: { at: 4, tone: "done" },
  pay_failed: { tone: "problem" },
  pay_late: { tone: "now" },
  cancelled: { tone: "closed" },
  cancelled_late: { tone: "closed" },
  cancelled_owes: { tone: "turn" },
  cancelled_refunding: { tone: "now" },
  cancelled_refunded: { tone: "closed" },
  returned: { tone: "closed" },
  returned_awaited: { tone: "now" },
  returned_owes: { tone: "turn" },
  returned_refunding: { tone: "now" },
  returned_refunded: { tone: "closed" },
  refunded: { tone: "closed" },
  refunded_unsent: { tone: "closed" },
  problem_to_return: { tone: "turn" },
  problem_on_its_way: { tone: "now" },
  problem_returned: { tone: "closed" },
  return_late: { tone: "problem" },
  return_to_refund: { tone: "turn" },
  return_waiting: { tone: "now" },
  return_received: { tone: "closed" },
  owes_refund: { tone: "turn" },
  refunding: { tone: "now" },
  part_refunded: { tone: "closed" },
  erased: { tone: "closed" },
} as const satisfies Record<
  string,
  { at: 0 | 1 | 2 | 3 | 4; tone: StepTone } | { at?: undefined; tone: JourneyTone }
>;

type StateKey = keyof typeof states;

export type JourneyFacts = Pick<
  Schemas["AdminOrderSummary"],
  | "status"
  | "payment_status"
  | "payment_method"
  | "fulfillment_status"
  | "carrier"
  | "change_waits"
  | "refund_on_its_way"
  | "exception_money"
  | "open_return"
  | "return_to_refund"
  | "return_awaited"
  | "return_due_at"
  | "email"
>;

export interface JourneyLine {
  key: StateKey;
  tone: JourneyTone;
  amount?: Schemas["MoneyView"];
  days?: number;
}

export interface Journey {
  steps?: { key: StepKey; state: StepState }[];
  lines: [JourneyLine, ...JourneyLine[]];
}

const isPaid = (o: JourneyFacts) =>
  o.payment_status === "paid" || o.payment_status === "partially_refunded";

function place(o: JourneyFacts): StateKey {
  const cod = o.payment_method === "cod" && o.payment_status !== "refunded";
  const pickup = o.carrier === "personal_pickup";
  const paid = isPaid(o);
  switch (o.status) {
    case "cancelled":
    case "returned": {
      if (o.status === "returned" && o.return_awaited) return "returned_awaited";
      if (o.exception_money || o.return_to_refund) return o.status;
      if (o.payment_status === "refunded") return `${o.status}_refunded`;
      if (owesMoney(o.status, o.payment_status))
        return o.refund_on_its_way ? `${o.status}_refunding` : `${o.status}_owes`;
      return o.status === "cancelled" && o.payment_status === "expired"
        ? "cancelled_late"
        : o.status;
    }
    case "pending":
      if (o.payment_status === "failed") return "pay_failed";
      if (o.payment_status === "expired") return "pay_late";
      if (o.payment_status !== "unpaid") return "money_coming";
      return o.payment_method === "bank_transfer" ? "to_transfer" : "to_pay";
    case "confirmed":
    case "processing":
      if (o.payment_status === "refunded") return "refunded_unsent";
      if (o.change_waits) return "change_to_pay";
      if (o.fulfillment_status === "label_created") return pickup ? "to_announce" : "to_hand_over";
      if (o.status === "processing") return pickup ? "preparing" : "packing";
      return pickup ? "to_prepare" : "to_pack";
    case "shipped":
      if (pickup) return cod && !paid ? "to_collect_cod" : "to_collect";
      if (cod) return paid ? "on_the_way_paid" : "on_the_way_cod";
      return "on_the_way";
    case "delivered":
      if (cod && !paid) return pickup ? "cash_to_record_pickup" : "cash_to_record";
      if (cod) return pickup ? "collected_paid" : "delivered_paid";
      return pickup ? "collected" : "delivered";
  }
}

const line = (key: StateKey, more?: Pick<JourneyLine, "amount" | "days">): JourneyLine => ({
  key,
  tone: states[key].tone,
  ...more,
});

function besides(o: JourneyFacts, at: StateKey, now: Date): JourneyLine[] {
  const found: JourneyLine[] = [];
  const problem = o.exception_money;
  if (problem) {
    const state = problemState(problem);
    if (state === "returned") found.push(line("problem_returned"));
    else if (state === "on_its_way") found.push(line("problem_on_its_way"));
    else found.push(line("problem_to_return", { amount: problem.to_return }));
  }
  const due = o.return_due_at;
  if (o.open_return && due && new Date(due) < now)
    found.push(line("return_late", { days: daysLate(due, now) }));
  else if (o.return_to_refund) found.push(line("return_to_refund"));
  else if (o.status !== "returned") {
    if (o.return_awaited) found.push(line("return_waiting"));
    else if (o.open_return) found.push(line("return_received"));
  }
  if (o.refund_on_its_way && !problem?.on_its_way.amount_minor && !at.endsWith("_refunding"))
    found.push(line("refunding"));
  else if (at === "returned_awaited" && isPaid(o) && !problem && !o.return_to_refund)
    found.push(line("owes_refund"));
  if (
    o.payment_status === "refunded" &&
    (o.status === "shipped" || o.status === "delivered" || at === "returned_awaited")
  )
    found.push(line("refunded"));
  if (o.payment_status === "partially_refunded" && o.status !== "cancelled")
    found.push(line("part_refunded"));
  if (isErased(o.email)) found.push(line("erased"));
  return found;
}

const urgency: Record<JourneyTone, number> = { problem: 0, turn: 1, now: 2, done: 3, closed: 4 };

export function journey(o: JourneyFacts, now = new Date()): Journey {
  const key = place(o);
  const state = states[key];
  const others = besides(o, key, now);
  const lines: Journey["lines"] = [line(key), ...others];
  lines.sort((a, b) => urgency[a.tone] - urgency[b.tone]);
  if (!("at" in state) || others.length) return { lines };
  const cod = o.payment_method === "cod" && !(isPaid(o) && o.status !== "delivered");
  const pickup = o.carrier === "personal_pickup";
  const names: StepKey[] = [
    cod ? "accepted" : "paid",
    "packed",
    pickup ? "ready" : "shipped",
    cod ? "paid" : pickup ? "collected" : "delivered",
  ];
  return {
    lines,
    steps: names.map((name, i) => ({
      key: name,
      state: i < state.at ? "done" : i === state.at ? state.tone : "ahead",
    })),
  };
}

type Details = Schemas["AdminOrder"];

export function journeyFacts(data: Details): JourneyFacts {
  const { order, withdrawals, refunds, exception_money } = data;
  const open = withdrawals.filter((w) => w.status === "open");
  const due = open.filter((w) => w.owed).map((w) => w.refund_due_at);
  return {
    status: order.status,
    payment_status: order.payment.status,
    payment_method: order.payment.method,
    fulfillment_status: order.fulfillment_status,
    carrier: order.shipping.carrier,
    email: order.email,
    change_waits: Boolean(order.payment.change),
    refund_on_its_way: refunds.some((refund) => refund.status === "pending"),
    exception_money,
    open_return: open.length > 0,
    return_to_refund: open.some((w) => w.to_refund),
    return_awaited: withdrawals.some((w) => !w.goods_received_at),
    return_due_at: due.toSorted((a, b) => Date.parse(a) - Date.parse(b))[0],
  };
}

type Action = MainStep | "receive" | "refund_return";
type PickupAction = "prepare" | "announce" | "hand_out";
const actions: Record<Action, { turn: boolean; pickup?: PickupAction }> = {
  create_label: { turn: true, pickup: "prepare" },
  start_processing: { turn: false },
  ship: { turn: true, pickup: "announce" },
  deliver: { turn: false, pickup: "hand_out" },
  collect: { turn: true },
  remit: { turn: false },
  refund: { turn: true },
  receive: { turn: false },
  refund_return: { turn: true },
};

export function nextAction(
  data: Parameters<typeof orderSteps>[0] & {
    order: { shipping: Pick<Schemas["ShippingSummary"], "carrier"> };
  },
  admin: boolean,
): { key: Action | PickupAction; turn: boolean } | undefined {
  const { returning, next } = orderSteps(data, admin);
  const back = data.withdrawals.find((w) => w.id === returning);
  const step = back && withdrawalSteps(back, admin).next;
  const key = step ? (step === "refund" ? "refund_return" : "receive") : next;
  if (!key) return undefined;
  const { turn, pickup } = actions[key];
  const inPerson = data.order.shipping.carrier === "personal_pickup";
  return { key: (inPerson && pickup) || key, turn };
}
