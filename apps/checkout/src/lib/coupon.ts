import type { CheckoutView } from "@platform/storefront-sdk/types";

const REASONS: ReadonlySet<string> = new Set([
  "coupon_not_found",
  "coupon_expired",
  "coupon_not_started",
  "coupon_exhausted",
  "coupon_min_subtotal",
  "coupon_currency_mismatch",
  "coupon_customer_limit",
]);

export function couponProblem(code: string | null): string | null {
  if (code === "rate_limited") return "checkout.too_many_tries";
  if (!code?.startsWith("coupon_")) return null;
  return REASONS.has(code) ? `checkout.${code}` : "checkout.coupon_invalid";
}

export interface Refusal {
  readonly code: string;
  readonly problem: string;
}

export const refusalOf = (typed: string, refusal: Refusal | null): string =>
  refusal?.code === typed.trim() ? refusal.problem : "";

export const waitsForApply = (
  typed: string,
  refusal: Refusal | null,
  coupon: CheckoutView["cart"]["coupon"],
): boolean => !coupon && typed.trim() !== "" && !refusalOf(typed, refusal);
