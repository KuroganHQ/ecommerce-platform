import { afterEach, expect, it, vi } from "vitest";

const part = (value: unknown) => btoa(JSON.stringify(value));
const jwt = `${part({})}.${part({ sub: "u1", exp: Date.now() / 1000 + 300 })}.`;

vi.stubGlobal("document", { documentElement: {} });
vi.stubGlobal("location", { search: "?shop=shop-a", origin: "http://admin.localhost" });
vi.stubGlobal("localStorage", { getItem: () => "shop-a", setItem: () => undefined });
let status = 200;
vi.stubGlobal("fetch", async (request: Request | string) =>
  typeof request === "string"
    ? Response.json({ token: jwt })
    : Response.json(status === 200 ? {} : { code: "refused" }, { status }),
);

const { api, queryClient, setTenantId, tenantHeader } = await import("./api.ts");
const { keepRowsOfSameShop, tenantKey } = await import("./me.ts");
const { bootstrapSession } = await import("./session.ts");
await import("./queries.ts");
await bootstrapSession();

const params = (id = "1") => ({ header: tenantHeader(), path: { id } });
const outdated = async (call: () => Promise<unknown>) => {
  queryClient.setQueryData(tenantKey("todo"), {});
  await call();
  return queryClient.getQueryState(tenantKey("todo"))?.isInvalidated;
};

afterEach(() => {
  status = 200;
});

it.each<[string, () => Promise<unknown>]>([
  [
    "a review is published",
    () =>
      api.PUT("/admin/v1/reviews/{id}/status", {
        params: params(),
        body: { status: "published" },
      }),
  ],
  ["an order is shipped", () => api.POST("/admin/v1/orders/{id}/ship", { params: params() })],
  [
    "a waiting change is dropped",
    () =>
      api.DELETE("/admin/v1/orders/{id}/edits/{edit}", {
        params: { ...params(), path: { id: "1", edit: "2" } },
      }),
  ],
  [
    "a return is refunded",
    () => api.POST("/admin/v1/withdrawals/{id}/refund", { params: params() }),
  ],
  [
    "a transfer is settled",
    () =>
      api.POST("/admin/v1/bank-transactions/{id}/resolve", {
        params: params(),
        body: { action: "dismiss" },
      }),
  ],
  [
    "stock is counted",
    () =>
      api.POST("/admin/v1/inventory/{variant_id}/adjustments", {
        params: { header: tenantHeader(), path: { variant_id: "1" } },
        body: { on_hand: 3 },
      }),
  ],
  [
    "stock is no longer tracked",
    () =>
      api.PUT("/admin/v1/inventory/{variant_id}", {
        params: { header: tenantHeader(), path: { variant_id: "1" } },
        body: { track: false, allow_backorder: false },
      }),
  ],
  [
    "products are archived",
    () =>
      api.POST("/admin/v1/products/status", {
        params: { header: tenantHeader() },
        body: { ids: ["1"], status: "archived" },
      }),
  ],
])("what waits is counted again after %s", async (_, call) => {
  expect(await outdated(call)).toBe(true);
});

const stockLists = async (call: () => Promise<unknown>) => {
  const keys = [tenantKey("products", {}), tenantKey("inventory", { state: ["low"] })];
  for (const key of keys) queryClient.setQueryData(key, {});
  await call();
  return keys.map((key) => queryClient.getQueryState(key)?.isInvalidated);
};

it.each<[string, () => Promise<unknown>]>([
  [
    "a return is received",
    () => api.POST("/admin/v1/withdrawals/{id}/receive", { params: params() }),
  ],
  [
    "a parcel comes back",
    () => api.POST("/admin/v1/orders/{id}/returned-to-sender", { params: params() }),
  ],
  [
    "an order is cancelled",
    () => api.POST("/admin/v1/orders/{id}/cancel", { params: params(), body: {} }),
  ],
  [
    "the goods of an order change",
    () =>
      api.POST("/admin/v1/orders/{id}/edits", {
        params: params(),
        body: { changes: {}, confirmation: "" },
      }),
  ],
  [
    "a transfer pays for a waiting change",
    () =>
      api.POST("/admin/v1/bank-transactions/{id}/resolve", {
        params: params(),
        body: { action: "dismiss" },
      }),
  ],
])("the product and stock lists are read again after %s", async (_, call) => {
  expect(await stockLists(call)).toEqual([true, true]);
});

it("a preview, a refused write and a published review leave the stock lists alone", async () => {
  const preview = () =>
    api.POST("/admin/v1/orders/{id}/refunds/preview", { params: params(), body: { lines: [] } });
  const publish = () =>
    api.PUT("/admin/v1/reviews/{id}/status", { params: params(), body: { status: "published" } });
  expect(await stockLists(preview)).toEqual([false, false]);
  expect(await stockLists(publish)).toEqual([false, false]);
  status = 409;
  const cancel = () => api.POST("/admin/v1/orders/{id}/cancel", { params: params(), body: {} });
  expect(await stockLists(cancel)).toEqual([false, false]);
});

it("reading, a preview, a refused write and other work leave the counts alone", async () => {
  const ship = () => api.POST("/admin/v1/orders/{id}/ship", { params: params() });
  const review = () => api.GET("/admin/v1/reviews", { params: { header: tenantHeader() } });
  const preview = () =>
    api.POST("/admin/v1/orders/{id}/refunds/preview", { params: params(), body: { lines: [] } });
  const archive = () => api.DELETE("/admin/v1/segments/{id}", { params: params() });
  expect(await outdated(review)).toBe(false);
  expect(await outdated(preview)).toBe(false);
  expect(await outdated(archive)).toBe(false);
  const file = () =>
    api.POST("/admin/v1/inventory/export", {
      params: { header: tenantHeader() },
      body: { locale: "en", filter: {} },
      parseAs: "blob",
    });
  expect(await outdated(file)).toBe(false);
  status = 409;
  expect(await outdated(ship)).toBe(false);
});

const save = () =>
  api.PUT("/admin/v1/pages/{id}", {
    params: params(),
    body: { kind: "legal", translations: [] },
  });
const publishLegal = () =>
  api.POST("/admin/v1/legal/publish", { params: { header: tenantHeader() } });

it("the go-live report is read again after a page is saved", async () => {
  const report = async () => {
    queryClient.setQueryData(tenantKey("go-live"), {});
    await save();
    return queryClient.getQueryState(tenantKey("go-live"))?.isInvalidated;
  };
  expect(await report()).toBe(true);
  status = 422;
  expect(await report()).toBe(false);
});

it("no page opens as the draft it was before all of them were published", async () => {
  const opened = async () => {
    queryClient.setQueryData(tenantKey("content-page", "1"), { status: "draft" });
    await publishLegal();
    return queryClient.getQueryData(tenantKey("content-page", "1"));
  };
  expect(await opened()).toBeUndefined();
  status = 422;
  expect(await opened()).toEqual({ status: "draft" });
});

it("keeps the rows of a list while a filter loads others, but never into another shop", () => {
  const before = { queryKey: tenantKey("orders", { status: ["new"] }) };
  expect(keepRowsOfSameShop(["row"], before)).toEqual(["row"]);
  setTenantId("shop-b");
  expect(keepRowsOfSameShop(["row"], before)).toBeUndefined();
  setTenantId("shop-a");
});
