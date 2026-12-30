import { describe, expect, it } from "vitest";
import openapi from "../../../../openapi.json";
import { accessOf, SCOPE_AREAS, scopesOf } from "./api-keys.ts";

describe("scopes of an API key", () => {
  it("offers every scope the server knows", () => {
    const offered = SCOPE_AREAS.flatMap((a) => a.levels.map((l) => `${a.area}:${l}`));
    expect([...offered].sort()).toEqual([...openapi.components.schemas.ApiScope.enum].sort());
  });

  it("sends one scope for each area with access", () => {
    expect(scopesOf({ orders: "write", customers: "read" })).toEqual([
      "orders:write",
      "customers:read",
    ]);
    expect(scopesOf({})).toEqual([]);
  });

  it("shows the stronger scope of an area", () => {
    expect(accessOf(["orders:read", "orders:write", "themes:read"])).toEqual({
      orders: "write",
      themes: "read",
    });
  });
});
