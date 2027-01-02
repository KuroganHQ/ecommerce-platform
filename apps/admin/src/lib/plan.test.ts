import { expect, test } from "vitest";
import { ApiError } from "./authed-fetch.ts";
import { daysUntil, needsPlan, noticeOf } from "./plan.ts";

const now = Date.parse("2027-01-02T12:00:00Z");
const inDays = (n: number) => new Date(now + n * 86_400_000).toISOString();

test("the shell speaks in the last week of the trial, in grace and when closed", () => {
  expect(noticeOf({ state: "managed" }, now)).toBeUndefined();
  expect(noticeOf({ state: "subscribed", plan: "grow" }, now)).toBeUndefined();
  expect(noticeOf({ state: "trial", ends_at: null }, now)).toBeUndefined();
  expect(noticeOf({ state: "trial", ends_at: inDays(7.1) }, now)).toBeUndefined();
  expect(noticeOf({ state: "trial", ends_at: inDays(7) }, now)).toEqual({ kind: "trial", days: 7 });
  const until = inDays(3);
  expect(noticeOf({ state: "grace", closes_at: until }, now)).toEqual({ kind: "grace", until });
  expect(noticeOf({ state: "closed", closed_at: inDays(-1) }, now)).toEqual({ kind: "closed" });
});

test("a day that has begun counts", () => {
  expect(daysUntil(inDays(0.2), now)).toBe(1);
  expect(daysUntil(inDays(-4), now)).toBe(0);
});

test("a closed shop sends people to the plans like a limit does", () => {
  const closed = new ApiError(409, "shop_closed");
  expect(needsPlan(closed)).toBe(true);
  expect(needsPlan(new ApiError(409, "cart_empty"))).toBe(false);
  expect(needsPlan(undefined)).toBe(false);
});
