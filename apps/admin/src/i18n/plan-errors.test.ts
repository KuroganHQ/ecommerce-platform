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

test("a test too many says how many the plan has and that nothing is lost", () => {
  const tests = { what: "experiments", used: 2, allowed: 2, needed: 1, plan: "grow" };
  expect(refused("plan_limit_reached", tests)).toBe(
    "Your plan allows 2 A/B tests a month and you started 2 this month. The prepared test stays saved. The Grow plan allows it.",
  );
});

test("a missing feature is named", () => {
  const missing = { what: "theme_code", plan: "grow" };
  expect(refused("plan_feature_missing", missing)).toBe(
    "Your plan does not include changing the code of the theme. The Grow plan does.",
  );
});
