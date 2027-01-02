import { flatten } from "@solid-primitives/i18n";
import { describe, expect, it } from "vitest";
import { cs } from "../i18n/cs.ts";
import { en } from "../i18n/en.ts";
import { sk } from "../i18n/sk.ts";
import type { Role, Schemas } from "./api.ts";
import { plan } from "./first-steps.ts";
import { canOpen } from "./nav.ts";
import { MOVE_PAGE } from "./signup.ts";

type Step = Schemas["FirstStep"];

const as = (role: Role) => ({ role, superadmin: false });
const step = (kind: Step["kind"], need: Step["need"], gap?: Step["gap"], more?: Partial<Step>) => ({
  kind,
  need,
  gap,
  ...more,
});
const EMPTY: Step[] = [
  step("product", "checkout", "price_list"),
  step("payment", "checkout", "payment"),
  step("delivery", "checkout", "delivery"),
  step("company", "law", "company"),
  step("legal_pages", "law", "legal_pages"),
  step("brand", "recommended", "logo"),
  step("domain", "recommended", "domain"),
];
const done = (steps: Step[], ...kinds: Step["kind"][]): Step[] =>
  steps.map((s) => (kinds.includes(s.kind) ? { ...s, gap: null } : s));
const REQUIRED = ["product", "payment", "delivery", "company", "legal_pages"] as const;

describe("the first steps of a shop", () => {
  it("opens the first unfinished required step and counts only the required ones", () => {
    const { canSell, required, recommended, next } = plan(done(EMPTY, "product"), as("owner"));
    expect(canSell).toBe(false);
    expect(next?.kind).toBe("payment");
    expect(required.map((s) => [s.kind, s.done])).toEqual([
      ["product", true],
      ["payment", false],
      ["delivery", false],
      ["company", false],
      ["legal_pages", false],
    ]);
    expect(recommended.map((s) => s.kind)).toEqual(["brand", "domain"]);
  });

  it("goes on with the recommended rest once the shop can sell", () => {
    const steps = [
      ...done(EMPTY, ...REQUIRED, "brand"),
      step("test_order", "recommended", "test_order", { shop_url: "https://sk.shop.example" }),
    ];
    const { canSell, recommended, next, shopUrl } = plan(steps, as("owner"));
    expect(canSell).toBe(true);
    expect(shopUrl).toBe("https://sk.shop.example");
    expect(next?.kind).toBe("domain");
    expect(recommended.at(-1)?.href).toBe("https://sk.shop.example");
  });

  it("leads to the very place where the gap is closed", () => {
    const place = (gap: Step["gap"], more?: Partial<Step>) =>
      plan([step("product", "checkout", gap, more)], as("owner")).next?.href;
    const market = { id: "m1", name: "Slovensko" };
    expect(place("price_list")).toBe("/price-lists");
    expect(place("product")).toBe("/products/new");
    expect(place("bring_products", { moving_from: "shopify" })).toBe(MOVE_PAGE.shopify);
    expect(place("product_draft", { product_id: "p1" })).toBe("/products/p1");
    expect(place("product_not_for_sale", { product_id: "p1", market })).toBe("/products/p1");
    expect(place("manufacturer", { product_id: "p1" })).toBe("/products/p1#compliance");
    expect(place("payment")).toBe("/settings/payments");
    expect(place("payment_test_only", { market })).toBe("/settings/payments?market=m1");
    expect(place("cash_without_delivery", { market })).toBe("/settings/shipping?market=m1");
    expect(place("delivery")).toBe("/settings/shipping");
    expect(place("carrier_off")).toBe("/settings/modules");
    expect(place("delivery_elsewhere", { market })).toBe("/settings/shipping?market=m1");
    expect(place("delivery_too_heavy", { market })).toBe("/settings/shipping?market=m1");
    expect(place("company")).toBe("/content/legal#legal-entity");
    expect(place("tax")).toBe("/settings/tax");
    expect(place("legal_pages")).toBe("/content/legal#legal-pages");
    expect(place("legal_pages_draft")).toBe("/content/legal#legal-checklist");
    expect(place("logo")).toBe("/settings/brand");
    expect(place("look")).toBe("/themes");
    expect(place("domain")).toBe("/settings/domains");
    expect(place("domain_waiting")).toBe("/settings/domains");
  });

  it("shows only what the person may do and never a page they may not open", () => {
    const kinds = (role: Role, steps = EMPTY) => {
      const { required, recommended } = plan(steps, as(role));
      const shown = [...required, ...recommended];
      for (const { href } of shown)
        if (href) expect(canOpen(href.replace(/[?#].*/, ""), as(role))).toBe(true);
      return shown.map((s) => s.kind);
    };
    expect(kinds("staff")).toEqual([]);
    const priced = [step("product", "checkout", "product"), ...EMPTY.slice(1)];
    expect(kinds("staff", priced)).toEqual(["product"]);
    const moving = [step("product", "checkout", "bring_products"), ...EMPTY.slice(1)];
    expect(kinds("staff", moving)).toEqual([]);
    expect(kinds("admin")).toEqual([...REQUIRED, "brand"]);
    expect(kinds("owner")).toEqual([...REQUIRED, "brand", "domain"]);
    expect(plan(done(priced, "product"), as("staff"))).toMatchObject({
      canSell: false,
      next: undefined,
    });
  });

  it("has a sentence and a button for every gap in every language", () => {
    const keys = (d: object) => Object.keys(flatten(d as Record<string, never>)).sort();
    for (const { firstSteps } of [cs, sk, en]) {
      expect(keys(firstSteps.why)).toEqual(keys(en.firstSteps.do));
      expect(keys(firstSteps.do)).toEqual(keys(en.firstSteps.do));
    }
  });
});
