import { t } from "@platform/storefront-sdk/format";
import { expect, test } from "vitest";
import cs from "../../../../crates/commerce/src/storefront/messages/cs.json";
import en from "../../../../crates/commerce/src/storefront/messages/en.json";
import sk from "../../../../crates/commerce/src/storefront/messages/sk.json";
import { couponProblem } from "./coupon";

const said = (m: Record<string, string>, code: string) => t(m, couponProblem(code) ?? "");

test("every refusal says its own reason", () => {
  expect(said(sk, "coupon_expired")).toBe("Platnosť tohto kódu sa už skončila.");
  expect(said(cs, "coupon_exhausted")).toBe("Tento kód je už vyčerpaný.");
  expect(said(en, "coupon_not_started")).toBe("This code is not valid yet.");
  expect(said(sk, "rate_limited")).toContain("o minútu");
});

test.each([
  ["sk", sk],
  ["cs", cs],
  ["en", en],
] as const)("%s answers each reason with one sentence that promises nothing", (_, m) => {
  const codes = ["not_found", "expired", "not_started", "exhausted", "min_subtotal"];
  const texts = [...codes, "currency_mismatch", "customer_limit"].map((c) =>
    said(m, `coupon_${c}`),
  );
  expect(new Set(texts).size).toBe(7);
  for (const text of texts) expect(text).toMatch(/^[^.!?{}]+\.$/);
});

test("a later reason still reads as a code that cannot be used", () => {
  expect(said(en, "coupon_something_new")).toContain("can no longer be used");
  expect(couponProblem("unknown_shipping_method")).toBeNull();
});
