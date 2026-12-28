import { describe, expect, it } from "vitest";
import { readable, recordHref, stateOf } from "./search-console.ts";

describe("the state of the connection", () => {
  it("is a delay when waiting solves it and broken when a person has to act", () => {
    const at = "2026-12-28T05:00:00Z";
    expect(stateOf({ problem: null, last_read_at: null })).toBe("waiting");
    expect(stateOf({ problem: null, last_read_at: at })).toBe("working");
    for (const problem of ["busy", "unreachable"] as const)
      expect(stateOf({ problem, last_read_at: at })).toBe("delayed");
    for (const problem of ["no_access", "not_covered", "platform_key"] as const)
      expect(stateOf({ problem, last_read_at: null })).toBe("broken");
  });
});

it("leads to the editor of the record behind an address", () => {
  const record = { id: "1", name: "x", locale: "cs", market_code: "cz", market_name: "Česko" };
  const href = (entity_type: "product" | "category" | "page", path: string) =>
    recordHref({ address: `https://shop.example${path}`, record: { ...record, entity_type } });
  expect(href("product", "/p/blog")).toBe("/products/1");
  expect(href("category", "/c/x")).toBe("/categories");
  expect(href("page", "/en/pages/x")).toBe("/content/pages/1");
  expect(href("page", "/en/blog/x")).toBe("/content/blog/1");
  expect(recordHref({ address: "https://shop.example/x", record: null })).toBeUndefined();
});

it("shows an address the way people read it", () => {
  expect(readable("https://shop.example/c/%C4%8Daj")).toBe("shop.example/c/čaj");
  expect(readable("https://shop.example/c/%zz")).toBe("shop.example/c/%zz");
});
