import { createQuery } from "@tanstack/solid-query";
import { ApiError, api, type Schemas, tenantHeader, tenantId, unwrap } from "./api.ts";
import { tenantKey } from "./me.ts";

export type ShopState = Schemas["ShopState"];
export type Feature = "experiments" | "theme_code";

/** How the shop stands and what it may use; everybody on the staff may ask. */
export function useShopPlan() {
  return createQuery(() => ({
    queryKey: tenantKey("plan"),
    queryFn: () => unwrap(api.GET("/admin/v1/plan", { params: { header: tenantHeader() } })),
    staleTime: 60_000,
    enabled: tenantId() !== null,
  }));
}

export const refusalOf = (error: unknown) => (error instanceof ApiError ? error.plan : undefined);

const DAY = 86_400_000;
/** The last days of the trial, when the shop says that it ends. */
const SOON_DAYS = 7;

export const daysUntil = (iso: string, now = Date.now()) =>
  Math.max(0, Math.ceil((Date.parse(iso) - now) / DAY));

export type Notice =
  | { kind: "trial"; days: number }
  | { kind: "grace"; until: string }
  | { kind: "closed" };

export function noticeOf(shop: ShopState, now = Date.now()): Notice | undefined {
  switch (shop.state) {
    case "trial": {
      const days = shop.ends_at ? daysUntil(shop.ends_at, now) : Number.POSITIVE_INFINITY;
      return days <= SOON_DAYS ? { kind: "trial", days } : undefined;
    }
    case "grace":
      return { kind: "grace", until: shop.closes_at };
    case "closed":
      return { kind: "closed" };
    default:
      return undefined;
  }
}
