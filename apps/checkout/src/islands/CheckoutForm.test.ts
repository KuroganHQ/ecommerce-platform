import type { CheckoutView } from "@platform/storefront-sdk/types";
import { renderToString } from "solid-js/web";
import { expect, test } from "vitest";
import sk from "../../../../crates/commerce/src/storefront/messages/sk.json";
import CheckoutForm from "./CheckoutForm";

const eur = (amount_minor: number) => ({
  amount_minor,
  currency: "EUR" as const,
  formatted: `${(amount_minor / 100).toFixed(2).replace(".", ",")} €`,
});

const VIEW = {
  cart: { version: 3, currency: "EUR", coupon: null, item_count: 2, lines: [] },
  ship_to_countries: ["SK"],
  shipping_methods: [],
  payment_methods: [],
  vat_decision: { treatment: "standard", reason: "consumer", vies: null },
  totals: {
    subtotal: eur(1040),
    discount: eur(0),
    shipping: eur(290),
    payment_fee: eur(0),
    vat: [],
    vat_total: eur(0),
    total: eur(1330),
  },
  legal: { terms_url: "/t", withdrawal_url: "/w", privacy_url: "/p", text_version: "1" },
  missing: [],
} as unknown as CheckoutView;

const shown = (change: object = {}) =>
  renderToString(() =>
    CheckoutForm({
      m: sk,
      locale: "sk",
      shopUrl: "/",
      mode: "isolated",
      initial: { ...VIEW, ...change },
    }),
  );

const discount = (html: string) =>
  html.match(/<details[^>]*>(?:(?!<\/details>).)*Mám zľavový kód.*?<\/details>/s)?.[0] ?? "";

const bar = (html: string) =>
  html.match(/<details[^>]*data-summary-bar.*?<\/details>/s)?.[0].replace(/<!--.*?-->/g, "") ?? "";

test("the phone bar names the total and holds the items and what makes the total up", () => {
  const cart = {
    ...VIEW.cart,
    lines: [{ quantity: 2, product_name: "Tričko", variant_label: "M", total: eur(1040) }],
  };
  const html = bar(shown({ cart }));
  const [handle, items] = html.split("</summary>");
  expect(handle).toContain("2 položky");
  expect(handle).toContain("13,30 €");
  expect(items).toContain("2× Tričko");
  expect(items).toContain("Tovar");
});

test("delivery costs nothing only once it is chosen", () => {
  expect(bar(shown())).toContain("zatiaľ nevybraná");
  const free = { ...VIEW.totals, shipping: eur(0) };
  const html = bar(shown({ shipping_method_id: "1", totals: free }));
  expect(html).not.toContain("zatiaľ nevybraná");
  expect(html).toContain("0,00 €");
});

test("a phone offers digits for the postcode only where every postcode is digits", () => {
  const postcode = (countries: string[]) =>
    shown({ ship_to_countries: countries }).match(/<input[^>]*name="postal-code"[^>]*>/)?.[0];
  expect(postcode(["CZ", "SK"])).toMatch(/inputmode="numeric"/i);
  expect(postcode(["SK", "PL"])).not.toMatch(/inputmode/i);
});

test("a delivery option shows its dates only when the shop entered days", () => {
  const option = (id: string, delivery: object | null) => ({
    id,
    name: `Kuriér ${id}`,
    carrier: "ppl",
    price: eur(290),
    delivery,
  });
  const html = shown({
    shipping_methods: [option("1", { from: "2027-01-05", to: "2027-01-07" }), option("2", null)],
  }).replaceAll("\u00a0", " ");
  expect(html).toContain("Doručenie medzi ut 5. 1. a št 7. 1.");
  expect(html.match(/Doručenie medzi/g)).toHaveLength(1);
});

test("the discount code stays folded until there is one", () => {
  const html = discount(shown());
  expect(html).toContain("Uplatniť");
  expect(html).not.toMatch(/^<details[^>]* open/);
});

test("an applied code is open and can be removed", () => {
  const coupon = { code: "VITAJTE10", applied: true, reason: null };
  const html = discount(shown({ cart: { ...VIEW.cart, coupon } }));
  expect(html).toMatch(/^<details[^>]* open/);
  expect(html).toContain("VITAJTE10");
  expect(html).toContain('aria-label="Odstrániť kód VITAJTE10"');
});

test("a code that stopped working says why", () => {
  const coupon = { code: "LETO", applied: false, reason: "coupon_expired" };
  expect(discount(shown({ cart: { ...VIEW.cart, coupon } }))).toContain(
    "Platnosť tohto kódu sa už skončila.",
  );
});
