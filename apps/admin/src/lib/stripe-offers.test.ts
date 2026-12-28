import { expect, test } from "vitest";
import { stripeOffers } from "./stripe-offers.ts";

const cards = ["card", "apple_pay", "google_pay"];

test.each([
  [
    "each method stands where Stripe's report puts it",
    { ready: true, capabilities: { card_payments: "active", blik_payments: "pending" } },
    [
      ["offered", cards],
      ["waiting", ["blik"]],
      ["off", ["p24"]],
    ],
  ],
  [
    "all are offered",
    {
      ready: true,
      capabilities: { card_payments: "active", blik_payments: "active", p24_payments: "active" },
    },
    [["offered", ["card", "apple_pay", "google_pay", "blik", "p24"]]],
  ],
  [
    "nothing is offered while the account cannot take payments, and what Stripe checks waits",
    { ready: false, capabilities: { card_payments: "pending", blik_payments: "active" } },
    [
      ["waiting", cards],
      ["unfinished", ["blik", "p24"]],
    ],
  ],
  [
    "an account whose report we do not hold is not known",
    { ready: true, capabilities: {} },
    [["unknown", ["card", "apple_pay", "google_pay", "blik", "p24"]]],
  ],
  [
    "a state we have no word for is not known, never offered",
    { ready: true, capabilities: { card_payments: "active", blik_payments: "paused" } },
    [
      ["offered", cards],
      ["off", ["p24"]],
      ["unknown", ["blik"]],
    ],
  ],
])("%s", (_, account, offers) => {
  expect(stripeOffers(account)).toEqual(offers);
});
