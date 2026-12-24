import { beforeEach, expect, it, vi } from "vitest";

const stored = new Map<string, string>();

async function selectedShop(search: string) {
  vi.resetModules();
  vi.stubGlobal("document", { documentElement: {} });
  vi.stubGlobal("location", { search, origin: "http://admin.localhost" });
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => stored.get(key) ?? null,
    setItem: (key: string, value: string) => stored.set(key, value),
  });
  return (await import("./api.ts")).tenantId();
}

beforeEach(() => stored.clear());

it("opens the shop a link names and stays in it", async () => {
  stored.set("admin.tenant", "shop-a");
  expect(await selectedShop("?shop=shop-b")).toBe("shop-b");
  expect(await selectedShop("")).toBe("shop-b");
});

it("keeps the last shop when the address names none", async () => {
  stored.set("admin.tenant", "shop-a");
  expect(await selectedShop("?q=shop")).toBe("shop-a");
});
