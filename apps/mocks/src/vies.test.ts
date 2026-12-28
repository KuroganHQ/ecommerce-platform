import { expect, test } from "vitest";
import { app } from "./app.ts";

test.each([
  ["2120123456", { valid: true }],
  ["2120123450", { valid: false }],
  ["2120123459", { actionSucceed: false, errorWrappers: [{ error: "MS_UNAVAILABLE" }] }],
])("VIES answers for %s by its last digit", async (vatNumber, expected) => {
  const res = await app.request("/vies/rest-api/check-vat-number", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ countryCode: "SK", vatNumber }),
  });
  expect(await res.json()).toMatchObject(expected);
});
