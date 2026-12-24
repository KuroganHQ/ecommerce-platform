import { expect, it, vi } from "vitest";
import { endpointLabel, failureReason } from "./deliveries.ts";

vi.hoisted(() =>
  Object.assign(globalThis, {
    document: { documentElement: {} },
    localStorage: { getItem: (key: string) => (key === "admin.locale" ? "en" : null) },
  }),
);

it("says why a delivery failed in words, for every reason the server writes", () => {
  for (const [stored, shown] of [
    ["HTTP 500", "The receiver has a problem on its side."],
    ["HTTP 503 from the OAuth endpoint", "The receiver has a problem on its side."],
    ["HTTP 429", "The receiver asked to slow down."],
    ["HTTP 404", "The receiver does not know this address."],
    ["HTTP 401: the platform rejected the request", "The receiver refused access."],
    ["HTTP 400: the platform rejected the request", "The receiver did not accept the message."],
    ["HTTP 401: Google refused the OAuth credentials", "The access keys were not accepted."],
    ["HTTP 302", "The receiver did not accept the message."],
    [
      "the 24 h retry window ended before this attempt ran",
      "The 24 hours for new tries were over.",
    ],
    ["webhook URLs must use https", "The address has to start with https."],
    ["only https addresses are allowed", "The address has to start with https."],
    ["subscription is disabled", "The webhook was inactive."],
    [
      "the address of erp.example is not a public internet address",
      "The address cannot be reached from the internet.",
    ],
    ["the platform's address is not public", "The address cannot be reached from the internet."],
    ["request failed: connection refused", "The receiver could not be reached."],
    ["the platform could not be reached", "The receiver could not be reached."],
    ["the response is larger than 65536 bytes", "The answer of the receiver was too long."],
    ["the answer was too large", "The answer of the receiver was too long."],
    ["pixel_id is not configured", "A required setting is missing."],
    ["GA4 validation reported problems with the event", "Google found a problem in the event."],
    ["ads consent withdrawn", "The visitor withdrew the consent to ads."],
    [
      "the order has no identifier the platform can match",
      "The order has nothing the platform could match with a person.",
    ],
  ])
    expect(failureReason(String(stored))).toBe(shown);
  expect(failureReason("something new")).toBe("something new");
});

it("tells webhooks on the same host apart by their path", () => {
  const urls = [
    "https://erp.example/orders",
    "https://erp.example/stock",
    "https://crm.example/in",
  ];
  expect(urls.map((url) => endpointLabel(url, urls))).toEqual([
    "erp.example/orders",
    "erp.example/stock",
    "crm.example",
  ]);
});
