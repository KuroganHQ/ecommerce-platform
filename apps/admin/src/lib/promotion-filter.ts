import type { Schemas } from "./api.ts";
import { type Filter, type Params, present, reader } from "./filter-params.ts";

export type CouponFilter = Filter<Schemas["CouponFilter"]>;
export type SaleFilter = Filter<Schemas["SaleFilter"]>;
type ReviewStatus = Schemas["ReviewStatus"];
export type ReviewFilter = Omit<Filter<Schemas["ReviewFilter"]>, "status"> & {
  status: ReviewStatus | "all";
};

export const COUPON_KINDS: readonly Schemas["DiscountKind"][] = [
  "percent",
  "fixed",
  "free_shipping",
];
export const SALE_KINDS = ["percent", "fixed"] as const;
export const SALE_STATES = ["scheduled", "running", "ended"] as const;
export const COUPON_STATES: readonly Schemas["DiscountState"][] = [...SALE_STATES, "used_up"];
export const REVIEW_STATUSES: readonly ReviewStatus[] = [
  "pending",
  "published",
  "rejected",
  "hidden",
];

export function couponFilter(params: Params): CouponFilter {
  const read = reader(params);
  return present({
    q: read.text("q"),
    kind: read.known("kind", COUPON_KINDS),
    state: read.known("state", COUPON_STATES),
  });
}

export function saleFilter(params: Params): SaleFilter {
  const read = reader(params);
  return present({
    q: read.text("q"),
    kind: read.known("kind", SALE_KINDS),
    state: read.known("state", SALE_STATES),
  });
}

export function reviewFilter(params: Params): ReviewFilter {
  const read = reader(params);
  const asked = read.text("status");
  const stars = read.known("rating", ["1", "2", "3", "4", "5"])?.map(Number);
  return {
    status: asked === "all" ? asked : (REVIEW_STATUSES.find((s) => s === asked) ?? "pending"),
    ...present({
      q: read.text("q"),
      rating: stars,
      replied: read.yesNo("replied"),
      written_from: read.day("written_from"),
      written_to: read.day("written_to"),
    }),
  };
}

export const reviewsAsked = ({ status, ...rest }: ReviewFilter) => ({
  ...rest,
  ...(status !== "all" && { status: [status] }),
});
