import { expect, test, vi } from "vitest";
import { customerFilter, subscriberFilter } from "./people-filter.ts";

vi.hoisted(() => Object.assign(globalThis, { document: { documentElement: {} } }));

test("a customers address becomes the filter the server knows", () => {
  expect(
    customerFilter({
      q: "nov",
      signed_up_from: "2026-07-01",
      locale: ["cs", "sk", "xx"],
      bought: "false",
      last_order_to: "2025-12-26",
      orders_min: "2",
      currency: "CZK",
      spent_min: "500000",
      newsletter: "true",
      view: "0197a8b2-0000-7000-8000-000000000001",
    }),
  ).toEqual({
    q: "nov",
    signed_up_from: "2026-07-01",
    locale: ["cs", "sk"],
    bought: false,
    last_order_to: "2025-12-26",
    orders_min: 2,
    currency: "CZK",
    spent_min: 500000,
    newsletter: true,
  });
});

test("what an address cannot mean is left out", () => {
  expect(
    customerFilter({
      signed_up_from: "2026-02-30",
      bought: "maybe",
      orders_max: "-1",
      spent_min: "100",
      currency: "USD",
    }),
  ).toEqual({});
  expect(customerFilter({ currency: "CZK" })).toEqual({});
});

test("a subscribers address holds the source and the day of the consent", () => {
  expect(
    subscriberFilter({
      status: "subscribed",
      source: ["import", "spam"],
      confirmed_from: "2026-01-01",
      confirmed_to: "2026-06-30",
      market_id: "not-an-id",
    }),
  ).toEqual({
    status: ["subscribed"],
    source: ["import"],
    confirmed_from: "2026-01-01",
    confirmed_to: "2026-06-30",
  });
});
