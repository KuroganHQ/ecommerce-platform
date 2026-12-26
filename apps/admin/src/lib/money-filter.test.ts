import { expect, test, vi } from "vitest";
import {
  archivedOrderFilter,
  paymentExceptionFilter,
  txFilter,
  withdrawalFilter,
} from "./money-filter.ts";

vi.hoisted(() => Object.assign(globalThis, { document: { documentElement: {} } }));

test("the address of the bank transactions carries every filter, old links included", () => {
  expect(
    txFilter({
      status: ["partial", "lost"],
      source: "connection",
      booked_from: "2026-07-01",
      booked_to: "2026-07-31",
      currency: "CZK",
      amount_min: "100000",
    }),
  ).toEqual({
    status: ["partial"],
    source: ["connection"],
    booked_from: "2026-07-01",
    booked_to: "2026-07-31",
    currency: "CZK",
    amount_min: 100000,
  });
  expect(txFilter({ q: "7001" })).toEqual({ q: "7001" });
});

test("payment problems are asked for by kind and day", () => {
  expect(paymentExceptionFilter({ kind: "late_payment", to: "2026-06-30", from: "soon" })).toEqual({
    kind: ["late_payment"],
    to: "2026-06-30",
  });
});

test("settled withdrawals are shown only when somebody asks for them", () => {
  expect(withdrawalFilter({})).toEqual({});
  expect(withdrawalFilter({ open: "true" })).toEqual({});
  expect(withdrawalFilter({ open: "false", overdue: "true" })).toEqual({
    open: false,
    overdue: true,
  });
  expect(withdrawalFilter({ state: ["awaited", "refunded"] })).toEqual({
    open: false,
    state: ["awaited", "refunded"],
  });
});

test("archived orders are asked for by day and by total in one currency", () => {
  expect(
    archivedOrderFilter({ placed_from: "2023-01-01", currency: "EUR", total_max: "5000" }),
  ).toEqual({ placed_from: "2023-01-01", currency: "EUR", total_max: 5000 });
});
