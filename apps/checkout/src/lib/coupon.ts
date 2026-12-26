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
