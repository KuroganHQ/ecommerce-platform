import { afterEach, expect, test, vi } from "vitest";
import { afterNewAttempt, leaveToPay, orderPaidFrom } from "./payment-return";

test.each([
  "https://shop.example/o/0b2a3f1e-6c4d-4e8a-9b1c-2d3e4f5a6b7c?returned=1",
  "https://shop.example/o/0b2a3f1e-6c4d-4e8a-9b1c-2d3e4f5a6b7c?utm_source=x&returned=1",
  `https://checkout.shop.example/o/${"a".repeat(64)}?payment_intent=pi_1&redirect_status=succeeded`,
])("a new attempt opens %s without the earlier attempt's return marker", (href) => {
  const next = afterNewAttempt(href);
  expect(new URL(next).search).toBe("");
  expect(new URL(next).pathname).toBe(new URL(href).pathname);
});

const ORDER = "https://shop.example/o/0b2a3f1e-6c4d-4e8a-9b1c-2d3e4f5a6b7c";
const bank = (id: string) => `https://bank.example/v1/auth?paymentId=${id}&x=1`;

function browser() {
  const kept = new Map<string, string>();
  vi.stubGlobal("location", { href: "https://shop.example/checkout", assign: vi.fn() });
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => kept.get(k) ?? null,
    setItem: (k: string, v: string) => kept.set(k, v),
    removeItem: (k: string) => kept.delete(k),
  });
  return kept;
}
afterEach(() => vi.unstubAllGlobals());

test("a customer back from the bank finds the order each payment was for", () => {
  browser();
  leaveToPay(bank("one"), `${ORDER}?returned=1`);
  expect(location.assign).toHaveBeenCalledWith(bank("one"));
  leaveToPay(bank("two"), "/o/other");
  expect(orderPaidFrom("?paymentId=one")).toBe(new URL(ORDER).pathname);
  expect(orderPaidFrom("?paymentId=two")).toBe("/o/other");
  expect(orderPaidFrom("?paymentId=three")).toBeNull();
  expect(orderPaidFrom("")).toBeNull();
});

test("a note behind the hash is remembered and taken off before the customer leaves", () => {
  browser();
  leaveToPay("https://gate.example/widget?sh=secret#paymentId=one", ORDER);
  expect(location.assign).toHaveBeenCalledWith("https://gate.example/widget?sh=secret");
  expect(orderPaidFrom("?paymentId=one")).toBe(new URL(ORDER).pathname);
  leaveToPay("https://pay.example/#section", ORDER);
  expect(location.assign).toHaveBeenLastCalledWith("https://pay.example/#section");
});

test("the last few payments are remembered, and a page without storage still leads to the bank", () => {
  const kept = browser();
  for (let i = 0; i < 30; i++) leaveToPay(bank(`p${i}`), `https://shop.example/o/${i}`);
  expect(orderPaidFrom("?paymentId=p29")).toBe("/o/29");
  expect(orderPaidFrom("?paymentId=p0")).toBeNull();
  expect(kept.size).toBe(1);
  vi.stubGlobal("localStorage", undefined);
  leaveToPay(bank("x"), ORDER);
  expect(location.assign).toHaveBeenLastCalledWith(bank("x"));
  expect(orderPaidFrom("?paymentId=x")).toBeNull();
});

test("a provider that names no payment in its link leaves nothing behind", () => {
  const kept = browser();
  leaveToPay("https://payu.example/pay/1", ORDER);
  expect(kept.size).toBe(0);
});
