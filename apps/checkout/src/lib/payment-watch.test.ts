import type { OrderPayment } from "@platform/storefront-sdk/types";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { watchPayment } from "./payment-watch";

const payment = (attempt: string, status = "pending") =>
  ({ status: "unpaid", attempt: { id: attempt, status } }) as OrderPayment;

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

function form(answers: OrderPayment[]) {
  const shown: OrderPayment[] = [];
  const reload = vi.fn();
  const read = vi.fn(async () => answers.shift() ?? null);
  const watch = watchPayment({
    attempt: "old",
    waiting: () => shown.at(-1)?.status !== "paid",
    read,
    show: (p) => shown.push(p),
    reload,
  });
  watch.start();
  return { shown, reload, read, watch };
}

test("the page loads again once the order has another payment request than its form", async () => {
  const f = form([payment("old"), payment("new"), payment("new")]);
  await vi.advanceTimersByTimeAsync(2_000);
  expect(f.shown).toHaveLength(1);
  expect(f.reload).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(20_000);
  expect(f.shown).toHaveLength(1);
  expect(f.reload).toHaveBeenCalledOnce();
  expect(f.read).toHaveBeenCalledTimes(2);
});

test("a paid order stops the questions without loading the page again", async () => {
  const f = form([{ ...payment("old", "succeeded"), status: "paid" } as OrderPayment]);
  await vi.advanceTimersByTimeAsync(20_000);
  expect(f.read).toHaveBeenCalledOnce();
  expect(f.reload).not.toHaveBeenCalled();
});

test("the questions end after three minutes and start again after a failed payment", async () => {
  const f = form([]);
  await vi.advanceTimersByTimeAsync(600_000);
  expect(f.read).toHaveBeenCalledTimes(90);
  f.watch.start();
  await vi.advanceTimersByTimeAsync(2_000);
  expect(f.read).toHaveBeenCalledTimes(91);
});
