import { expect, test, vi } from "vitest";
import { rangeText } from "./filter-params.ts";
import { orderFilter } from "./order-filter.ts";

vi.hoisted(() =>
  Object.assign(globalThis, {
    document: { documentElement: {} },
    localStorage: { getItem: (key: string) => (key === "admin.locale" ? "en" : null) },
  }),
);

const market = "0197a8b2-07b4-7f34-b76f-2d5c31300549";

test("the address of the page carries every filter", () => {
  expect(
    orderFilter({
      q: "jana",
      to_ship: "true",
      status: "confirmed",
      payment_status: "paid",
      payment_method: "bank_transfer",
      market_id: market,
      customer_id: market,
      placed_from: "2026-07-01",
      placed_to: "2026-07-31",
      currency: "CZK",
      total_min: "100000",
      total_max: "250050",
    }),
  ).toEqual({
    q: "jana",
    to_ship: true,
    status: ["confirmed"],
    payment_status: ["paid"],
    payment_method: ["bank_transfer"],
    market_id: [market],
    customer_id: market,
    placed_from: "2026-07-01",
    placed_to: "2026-07-31",
    currency: "CZK",
    total_min: 100000,
    total_max: 250050,
  });
  expect(orderFilter({})).toEqual({});
});

test("a repeated key holds several values, each one once", () => {
  const other = "0197a8b2-07b4-7f34-b76f-2d5c31300550";
  expect(
    orderFilter({
      status: ["processing", "lost", "confirmed", "processing"],
      payment_status: ["maybe"],
      payment_method: ["cod", "gopay"],
      market_id: [market, "cz", other],
    }),
  ).toEqual({
    status: ["processing", "confirmed"],
    payment_method: ["cod", "gopay"],
    market_id: [market, other],
  });
  const markets = Array.from({ length: 51 }, (_, i) => `${market.slice(0, -2)}${i + 10}`);
  expect(orderFilter({ market_id: markets }).market_id).toHaveLength(50);
});

test("what the server would refuse is ignored", () => {
  expect(
    orderFilter({
      q: "",
      to_ship: "yes",
      status: "lost",
      payment_status: "maybe",
      payment_method: "barter",
      market_id: "cz",
      placed_from: "2026-02-30",
      placed_to: "yesterday",
      currency: "CZK",
      total_min: "1.5",
      total_max: "-3",
    }),
  ).toEqual({});
  expect(orderFilter({ total_min: "100" })).toEqual({});
  expect(orderFilter({ currency: "USD", total_min: "100" })).toEqual({});
});

test("a range reads as words, whichever end is open", () => {
  expect(rangeText("1 Jul", "3 Jul")).toBe("1 Jul – 3 Jul");
  expect(rangeText("1 Jul", "1 Jul")).toBe("1 Jul");
  expect(rangeText("1 Jul", undefined)).toBe("from 1 Jul");
  expect(rangeText(undefined, "3 Jul")).toBe("up to 3 Jul");
  expect(rangeText(undefined, undefined)).toBeUndefined();
});
