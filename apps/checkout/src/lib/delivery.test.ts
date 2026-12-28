import { expect, test } from "vitest";
import cs from "../../../../crates/commerce/src/storefront/messages/cs.json";
import en from "../../../../crates/commerce/src/storefront/messages/en.json";
import sk from "../../../../crates/commerce/src/storefront/messages/sk.json";
import { deliveryText, statusText } from "./delivery";

const week = { from: "2027-01-05", to: "2027-01-07" };
const said = (m: Record<string, string>, locale: string, method: object) =>
  deliveryText(m, locale, { carrier: "ppl", delivery: week, ...method })?.replaceAll("\u00a0", " ");

test("the expected dates read naturally in each language", () => {
  expect(said(sk, "sk", {})).toBe("Doručenie medzi ut 5. 1. a št 7. 1.");
  expect(said(cs, "cs", {})).toBe("Doručení mezi út 5. 1. a čt 7. 1.");
  expect(said(en, "en", {})).toBe("Delivery between Tue, Jan 5 and Thu, Jan 7");
});

test("one day is one day, and a personal pickup is collected", () => {
  const delivery = { from: week.from, to: week.from };
  expect(said(sk, "sk", { delivery })).toBe("Doručenie: utorok 5. 1.");
  expect(said(en, "en", { delivery })).toBe("Delivery: Tuesday, Jan 5");
  expect(said(cs, "cs", { carrier: "personal_pickup" })).toBe(
    "K vyzvednutí mezi út 5. 1. a čt 7. 1.",
  );
});

test('a single Monday never reads as "after" that date', () => {
  const delivery = { from: "2027-01-04", to: "2027-01-04" };
  expect(said(sk, "sk", { delivery })).toBe("Doručenie: pondelok 4. 1.");
  expect(said(cs, "cs", { delivery })).toBe("Doručení: pondělí 4. 1.");
});

test("a method without days promises nothing", () => {
  expect(deliveryText(sk, "sk", { carrier: "ppl", delivery: null })).toBeNull();
});

test("goods handed over in person are ready and handed over, never shipped", () => {
  for (const [m, ready, handedOver, shipped] of [
    [cs, "Připravená k vyzvednutí", "Předaná", "Odeslaná"],
    [sk, "Pripravená na vyzdvihnutie", "Odovzdaná", "Odoslaná"],
    [en, "Ready for pickup", "Handed over", "Shipped"],
  ] as const) {
    expect(statusText(m, "shipped", "personal_pickup")).toBe(ready);
    expect(statusText(m, "delivered", "personal_pickup")).toBe(handedOver);
    expect(statusText(m, "processing", "personal_pickup")).toBe(m["order.status.processing"]);
    expect(statusText(m, "shipped", "packeta_pickup")).toBe(shipped);
    expect(statusText(m, "shipped", "gls_point")).toBe(shipped);
  }
});
