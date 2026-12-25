import { expect, test } from "vitest";
import { afterNewAttempt } from "./payment-return";

test.each([
  "https://shop.example/o/0b2a3f1e-6c4d-4e8a-9b1c-2d3e4f5a6b7c?returned=1",
  "https://shop.example/o/0b2a3f1e-6c4d-4e8a-9b1c-2d3e4f5a6b7c?utm_source=x&returned=1",
  `https://checkout.shop.example/o/${"a".repeat(64)}?payment_intent=pi_1&redirect_status=succeeded`,
])("a new attempt opens %s without the earlier attempt's return marker", (href) => {
  const next = afterNewAttempt(href);
  expect(new URL(next).search).toBe("");
  expect(new URL(next).pathname).toBe(new URL(href).pathname);
});
