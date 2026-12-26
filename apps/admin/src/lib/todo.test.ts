import { flatten } from "@solid-primitives/i18n";
import { describe, expect, it } from "vitest";
import { cs } from "../i18n/cs.ts";
import { en } from "../i18n/en.ts";
import { pluralForm } from "../i18n/plural.ts";
import { sk } from "../i18n/sk.ts";
import { type Access, canOpen } from "./nav.ts";
import { greeting, todoRows, waitingCounts } from "./todo.ts";

const staff: Access = { role: "staff", superadmin: false };
const waiting = {
  orders_to_ship: 3,
  oldest_order_at: "2026-12-18T09:00:00Z",
  payment_exceptions: 1,
  withdrawals: 2,
  next_refund_due_at: "2026-12-28T09:00:00Z",
  products_to_restock: 4,
  reviews: 5,
  oldest_review_at: "2026-12-19T09:00:00Z",
  new_shop: false,
};

describe("what waits for staff", () => {
  it("links every kind to the list with the counted rows", () => {
    const before = new Date("2026-12-24T09:00:00Z");
    expect(todoRows(waiting, staff, before).map((r) => [r.href, r.count, r.detail?.date])).toEqual([
      ["/orders?to_ship=true", 3, "2026-12-18T09:00:00Z"],
      ["/payments/exceptions", 1, undefined],
      ["/withdrawals", 2, "2026-12-28T09:00:00Z"],
      ["/products?status=active&stock=low&allow_backorder=false", 4, undefined],
      ["/marketing/reviews", 5, "2026-12-19T09:00:00Z"],
    ]);
  });

  it("says how late the refund is once its deadline has passed", () => {
    const after = new Date("2026-12-30T10:00:00Z");
    const row = todoRows(waiting, staff, after).find((r) => r.href === "/withdrawals");
    expect(row?.detail).toEqual({ late: 2 });
  });

  it("leaves out kinds with nothing waiting", () => {
    const quiet = { ...waiting, orders_to_ship: 0, reviews: 0 };
    expect(todoRows(quiet, staff).map((r) => r.href)).toEqual([
      "/payments/exceptions",
      "/withdrawals",
      "/products?status=active&stock=low&allow_backorder=false",
    ]);
  });

  it("leaves out pages the person may not open", () => {
    expect(todoRows(waiting, { role: undefined, superadmin: false })).toEqual([]);
  });
});

describe("the counts in the menu", () => {
  const rows = todoRows(waiting, staff);

  it("a page counts its own waiting work, a section everything inside it", () => {
    const counts = waitingCounts(rows);
    expect(counts.page("/orders")).toBe(3);
    expect(counts.page("/withdrawals")).toBe(2);
    expect(counts.section("orders")).toBe(6);
    expect(counts.section("marketing")).toBe(5);
    expect(counts.page("/products")).toBe(4);
    expect(counts.section("products")).toBe(4);
  });

  it("nothing waiting is no count", () => {
    const counts = waitingCounts(rows);
    expect(counts.page("/customers")).toBe(0);
    expect(counts.section("customers")).toBe(0);
    expect(waitingCounts([]).section("orders")).toBe(0);
  });
});

describe("the greeting", () => {
  it("names the orders to ship first", () => {
    expect(greeting(todoRows(waiting, staff))).toEqual({ text: "home.greetOrders", count: 3 });
  });

  it("else says how many things wait", () => {
    const noOrders = todoRows({ ...waiting, orders_to_ship: 0 }, staff);
    expect(greeting(noOrders)).toEqual({ text: "home.greetOther", count: 12 });
  });

  it("has no count when nothing waits", () => {
    expect(greeting([])).toBeUndefined();
  });
});

it("a page opens by the role its menu entry asks for", () => {
  const admin: Access = { role: "admin", superadmin: false };
  expect(canOpen("/experiments", staff)).toBe(false);
  expect(canOpen("/experiments", admin)).toBe(true);
  expect(canOpen("/platform/jobs", admin)).toBe(false);
  expect(canOpen("/platform/jobs", { ...staff, superadmin: true })).toBe(true);
  expect(canOpen("/no-such-page", admin)).toBe(false);
});

it.each([
  ["cs", cs, "recenze ke schválení", "recenze ke schválení", "recenzí ke schválení"],
  ["sk", sk, "recenzia na schválenie", "recenzie na schválenie", "recenzií na schválenie"],
  ["en", en, "review to approve", "reviews to approve", "reviews to approve"],
])("%s counts 1, 2 to 4, and 5 or more", (locale, dictionary, one, few, many) => {
  const texts = flatten(dictionary);
  const text = (n: number) => texts[`home.reviews.${pluralForm(n, locale)}`];
  expect([1, 2, 4, 5, 21].map(text)).toEqual(
    [one, few, few, many, many].map((words) => `{{count}} ${words}`),
  );
});
