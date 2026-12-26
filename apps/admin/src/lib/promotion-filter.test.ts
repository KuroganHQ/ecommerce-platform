import { expect, test, vi } from "vitest";
import { couponFilter, reviewFilter, reviewsAsked, saleFilter } from "./promotion-filter.ts";

vi.hoisted(() => Object.assign(globalThis, { document: { documentElement: {} } }));

test("coupons and sales are asked for by name, kind and what they do now", () => {
  expect(couponFilter({ q: "jaro", kind: "free_shipping", state: ["used_up", "lost"] })).toEqual({
    q: "jaro",
    kind: ["free_shipping"],
    state: ["used_up"],
  });
  expect(saleFilter({ kind: "free_shipping", state: ["running", "used_up"] })).toEqual({
    state: ["running"],
  });
});

test("reviews start with those to approve, and all of them have an address of their own", () => {
  expect(reviewFilter({})).toEqual({ status: "pending" });
  expect(reviewsAsked(reviewFilter({}))).toEqual({ status: ["pending"] });
  const all = reviewFilter({ status: "all", rating: ["1", "6"], replied: "false" });
  expect(all).toEqual({ status: "all", rating: [1], replied: false });
  expect(reviewsAsked(all)).toEqual({ rating: [1], replied: false });
});
