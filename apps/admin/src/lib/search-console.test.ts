import { describe, expect, it, vi } from "vitest";

const part = (value: unknown) => btoa(JSON.stringify(value));
let account = "u1";
let respond = (_: Response): void => undefined;
let answer = Promise.resolve(Response.json({}));
vi.stubGlobal("document", { documentElement: {} });
vi.stubGlobal("location", { search: "?shop=shop-a", origin: "http://admin.localhost" });
vi.stubGlobal("localStorage", { getItem: () => "shop-a", setItem: () => undefined });
vi.stubGlobal("fetch", async (request: Request | string) =>
  typeof request === "string"
    ? Response.json({
        token: `${part({})}.${part({ sub: account, exp: Date.now() / 1000 + 300 })}.`,
      })
    : answer,
);

const { queryClient, setTenantId } = await import("./api.ts");
const { tenantKey } = await import("./me.ts");
const { bootstrapSession, refreshToken } = await import("./session.ts");
const { checkProperty, readable, recordHref, stateOf, tickedAtFirst } = await import(
  "./search-console.ts"
);
await bootstrapSession();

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

describe("the answer of a connection check", () => {
  const check = async (reply: Response, meanwhile: () => unknown) => {
    answer = new Promise((resolve) => {
      respond = resolve;
    });
    const checked = checkProperty("https://shop.example/");
    await meanwhile();
    respond(reply);
    return checked;
  };
  const stored = () =>
    queryClient
      .getQueryCache()
      .findAll()
      .filter((q) => q.queryKey.includes("search-console"));

  it("is kept for the shop that asked", async () => {
    expect(await check(Response.json({ hosts: ["a"] }), () => undefined)).toBe(true);
    expect(queryClient.getQueryData(tenantKey("search-console"))).toEqual({ hosts: ["a"] });
    queryClient.clear();
  });

  it.each([200, 409])("is thrown away when the shop has changed (%i)", async (status) => {
    const reply = Response.json({ code: "search_console_no_access" }, { status });
    expect(await check(reply, () => setTenantId("shop-b"))).toBe(false);
    expect(stored()).toEqual([]);
    setTenantId("shop-a");
  });

  it("is thrown away when the account has changed", async () => {
    const other = async () => {
      account = "u2";
      await refreshToken();
    };
    expect(await check(Response.json({ hosts: ["a"] }), other)).toBe(false);
    expect(stored()).toEqual([]);
  });

  it("is an error when Google refuses the shop that asked", async () => {
    const reply = Response.json({ code: "search_console_no_access" }, { status: 409 });
    await expect(check(reply, () => undefined)).rejects.toMatchObject({
      code: "search_console_no_access",
    });
  });
});

it("leaves a text with words that only searches have for a person to tick", () => {
  const change = (field: string) => ({ locale: "cs", field, before: null, after: "x" });
  const changes = [change("seo_title"), change("seo_description")];
  const ticked = (warnings: string[]) => tickedAtFirst({ changes, warnings }).map((c) => c.field);
  expect(ticked([])).toEqual(["seo_title", "seo_description"]);
  expect(ticked(["The term Volt is not kept"])).toEqual(["seo_title", "seo_description"]);
  expect(ticked(["not_on_page:seo_description:voda"])).toEqual(["seo_title"]);
  expect(ticked(["not_on_page:seo_title:a", "not_on_page:seo_description:b"])).toEqual([]);
});
