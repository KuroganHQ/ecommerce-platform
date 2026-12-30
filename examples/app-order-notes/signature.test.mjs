import { createHmac } from "node:crypto";
import { expect, it } from "vitest";
import { isSigned } from "./server.mjs";

const secret = "whsec_test";
const body = '{"type":"order.created"}';
const sign = (time, text, key = secret) =>
  `t=${time},v1=${createHmac("sha256", key).update(`${time}.${text}`).digest("hex")}`;

it("accepts only a fresh message signed with the app's own secret", () => {
  expect(isSigned(sign(1000, body), body, secret, 1010)).toBe(true);
  expect(isSigned(sign(1000, body), body, secret, 1301)).toBe(false);
  expect(isSigned(sign(1000, body), '{"type":"app.uninstalled"}', secret, 1010)).toBe(false);
  expect(isSigned(sign(1000, body, "whsec_other"), body, secret, 1010)).toBe(false);
  expect(isSigned(undefined, body, secret, 1010)).toBe(false);
});
