import type { OrderPayment } from "@platform/storefront-sdk/types";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { watchPayment } from "./payment-watch";

const payment = (attempt: string, attemptStatus = "pending", status = "unpaid") =>
  ({ status, attempt: { id: attempt, status: attemptStatus } }) as OrderPayment;

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

function page(answers: OrderPayment[], initial = payment("old")) {
  const shown: string[] = [];
  const reload = vi.fn();
  const read = vi.fn(async () => answers.shift() ?? null);
  const watch = watchPayment({ initial, read, show: (p) => shown.push(p.status), reload });
  watch.start();
  return { shown, reload, read, watch };
}

const failed = payment("old", "failed", "failed");
const replaced = payment("new");

test.each([
  ["while its form waits", [payment("old"), replaced, replaced], payment("old")],
  ["after a payment failed on it", [failed, replaced, replaced], payment("old")],
  ["when it opened after a failed payment", [failed, replaced, replaced], failed],
])(
  "the page loads again once, %s, when the order has another payment request",
  async (_, answers, initial) => {
    const p = page([...answers], initial);
    await vi.advanceTimersByTimeAsync(20_000);
    expect(p.shown).toEqual([answers[0]?.status]);
    expect(p.reload).toHaveBeenCalledOnce();
    expect(p.read).toHaveBeenCalledTimes(2);
  },
);

test.each(["paid", "expired", "refunded"])(
  "the page stops asking once the order is %s",
  async (status) => {
    const p = page([payment("old", "succeeded", status)]);
    await vi.advanceTimersByTimeAsync(20_000);
    expect(p.read).toHaveBeenCalledOnce();
    expect(p.reload).not.toHaveBeenCalled();
  },
);

const stripe = { method: "stripe", attempt: { id: "old", status: "pending" } };
const waiting = { ...stripe, status: "unpaid" } as OrderPayment;
const paid = { ...stripe, status: "paid" } as OrderPayment;

test("the page of a waiting change loads again once its time to pay is over", async () => {
  const change = { id: "c" } as NonNullable<OrderPayment["change"]>;
  const open = { ...payment("old", "pending", "paid"), change };
  const over = { ...open, checking_until: "2026-12-25T09:30:00Z" };
  const p = page([open, over], open);
  await vi.advanceTimersByTimeAsync(20_000);
  expect(p.reload).toHaveBeenCalledOnce();
  const loaded = page([over, over], over);
  await vi.advanceTimersByTimeAsync(4_000);
  expect(loaded.reload).not.toHaveBeenCalled();
});

test("the page asks on until it can name what the customer used", async () => {
  const p = page([waiting, paid, { ...paid, paid_with: "blik" }], waiting);
  await vi.advanceTimersByTimeAsync(20_000);
  expect(p.read).toHaveBeenCalledTimes(3);
});

test("a page of an order paid before does not ask for a name", async () => {
  const p = page([], paid);
  await vi.advanceTimersByTimeAsync(20_000);
  expect(p.read).not.toHaveBeenCalled();
});

test("the page stops asking after three minutes, until something starts it again", async () => {
  const p = page([]);
  await vi.advanceTimersByTimeAsync(600_000);
  expect(p.read).toHaveBeenCalledTimes(90);
  p.watch.start();
  await vi.advanceTimersByTimeAsync(2_000);
  expect(p.read).toHaveBeenCalledTimes(91);
});

test("the page loads again once the difference of a change is paid", async () => {
  const waits = { ...payment("a", "pending", "paid"), change: { id: "c" } } as OrderPayment;
  const p = page([waits, payment("a", "succeeded", "paid")], waits);
  await vi.advanceTimersByTimeAsync(20_000);
  expect(p.shown).toEqual(["paid"]);
  expect(p.reload).toHaveBeenCalledOnce();
  expect(p.read).toHaveBeenCalledTimes(2);
});

const atBank = { ...payment("old"), at_bank: { accepted: false } } as OrderPayment;

test("a payment at the bank is watched for an hour, after 3 minutes twice a minute", async () => {
  const p = page(Array(1_000).fill(atBank), atBank);
  await vi.advanceTimersByTimeAsync(3 * 60_000);
  expect(p.read).toHaveBeenCalledTimes(90);
  await vi.advanceTimersByTimeAsync(60_000);
  expect(p.read).toHaveBeenCalledTimes(92);
  await vi.advanceTimersByTimeAsync(2 * 3_600_000);
  expect(p.read).toHaveBeenCalledTimes(90 + 57 * 2);
});

test("an open TatraPay payment is watched for an hour before the bank has said anything", async () => {
  const started = { ...payment("old"), method: "tatrapay" } as OrderPayment;
  const paid = { ...payment("old", "succeeded", "paid"), method: "tatrapay" } as OrderPayment;
  const p = page([...Array(94).fill(started), paid], started);
  await vi.advanceTimersByTimeAsync(5 * 60_000 + 30_000);
  expect(p.shown.at(-1)).toBe("paid");
});
