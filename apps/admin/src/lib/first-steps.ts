import type { Role, Schemas } from "./api.ts";
import { hasRole } from "./api.ts";
import type { Access } from "./nav.ts";
import { MOVE_PAGE } from "./signup.ts";

type Step = Schemas["FirstStep"];
type Gap = NonNullable<Step["gap"]>;

const DOES: Record<Step["kind"], Role> = {
  product: "staff",
  payment: "admin",
  delivery: "admin",
  company: "admin",
  legal_pages: "admin",
  brand: "admin",
  domain: "owner",
  test_order: "staff",
};

const ADMIN_GAPS: readonly Gap[] = ["price_list", "bring_products"];

const inMarket = (path: string, step: Step) =>
  step.market ? `${path}?market=${step.market.id}` : path;
const product = (step: Step) => `/products/${step.product_id}`;

const PLACE: Record<Exclude<Gap, "test_order">, (step: Step) => string> = {
  price_list: () => "/price-lists",
  product: () => "/products/new",
  bring_products: (step) => MOVE_PAGE[step.moving_from ?? "other"],
  product_draft: product,
  product_not_for_sale: product,
  manufacturer: (step) => `${product(step)}#compliance`,
  payment: (step) => inMarket("/settings/payments", step),
  payment_test_only: (step) => inMarket("/settings/payments", step),
  cash_without_delivery: (step) => inMarket("/settings/shipping", step),
  delivery: (step) => inMarket("/settings/shipping", step),
  carrier_off: () => "/settings/modules",
  delivery_elsewhere: (step) => inMarket("/settings/shipping", step),
  delivery_too_heavy: (step) => inMarket("/settings/shipping", step),
  company: () => "/content/legal#legal-entity",
  tax: () => "/settings/tax",
  legal_pages: () => "/content/legal#legal-pages",
  legal_pages_draft: () => "/content/legal#legal-checklist",
  logo: () => "/settings/brand",
  look: () => "/themes",
  domain: () => "/settings/domains",
  domain_waiting: () => "/settings/domains",
};

export type PlannedStep = Pick<Step, "kind" | "need"> & {
  market?: string;
} & ({ done: true; gap?: undefined; href?: undefined } | { done: false; gap: Gap; href: string });

export type OpenStep = Extract<PlannedStep, { done: false }>;

export function plan(steps: readonly Step[], access: Access) {
  const planned = steps.flatMap((step): PlannedStep[] => {
    const { kind, need, gap, market } = step;
    if (!hasRole(access.role, gap && ADMIN_GAPS.includes(gap) ? "admin" : DOES[kind])) return [];
    if (!gap) return [{ kind, need, done: true }];
    const href = gap === "test_order" ? step.shop_url : PLACE[gap](step);
    return href ? [{ kind, need, done: false, gap, href, market: market?.name }] : [];
  });
  const required = planned.filter((s) => s.need !== "recommended");
  const recommended = planned.filter((s) => s.need === "recommended");
  const canSell = steps.every((s) => s.need === "recommended" || !s.gap);
  const next = (canSell ? recommended : required).find((s): s is OpenStep => !s.done);
  const shopUrl = steps.find((s) => s.kind === "test_order")?.shop_url;
  return { canSell, required, recommended, next, shopUrl };
}
