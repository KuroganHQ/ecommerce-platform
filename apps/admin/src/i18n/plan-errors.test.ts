import { expect, test, vi } from "vitest";
import { ApiError, type PlanRefusal } from "../lib/authed-fetch.ts";

vi.stubGlobal("document", { documentElement: {} });
vi.stubGlobal("localStorage", { getItem: () => "en", setItem: () => undefined });
const { errorMessage } = await import("./index.ts");

const refused = (code: string, plan: PlanRefusal) =>
  errorMessage(new ApiError(402, code, undefined, undefined, plan));

test("a full plan is said with its numbers and the plan that has room", () => {
  const products = { what: "products", used: 500, allowed: 500, needed: 1 };
  expect(refused("plan_limit_reached", { ...products, plan: "grow" })).toBe(
    "Your plan allows 500 active products and you have 500. The product stays as it was. The Grow plan allows it.",
  );
  expect(refused("plan_limit_reached", products)).toContain("No larger plan is on offer.");
});

test("a newsletter says how many it needs and how many are left", () => {
  const emails = { what: "emails", used: 4_000, allowed: 5_000, needed: 1_200, plan: "grow" };
  expect(refused("plan_limit_reached", emails)).toBe(
    "This newsletter goes to 1,200 people and your plan has 1,000 emails left for the month. The Grow plan allows it.",
  );
});

test("a missing feature is named", () => {
  const missing = { what: "experiments", plan: "grow" };
  expect(refused("plan_feature_missing", missing)).toBe(
    "Your plan has no A/B tests. The Grow plan has them.",
  );
});
