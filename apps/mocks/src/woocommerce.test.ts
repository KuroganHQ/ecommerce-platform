import { expect, test } from "vitest";
import { app } from "./app.ts";
import { KEY, LIMITED_KEY, LOGIN } from "./woocommerce.ts";

const basic = (who: { user: string; password: string }) => ({
  authorization: `Basic ${Buffer.from(`${who.user}:${who.password}`).toString("base64")}`,
});
const get = (path: string, who?: { user: string; password: string }) =>
  app.request(`/woo/${path}`, who && { headers: basic(who) });
const ids = async (res: Response) => ((await res.json()) as { id: number }[]).map((v) => v.id);

test("products need the key and come in windows by id", async () => {
  expect((await get("shop/wp-json/wc/v3/products")).status).toBe(401);
  expect((await get("shop/wp-json/wc/v3/products", { ...KEY, password: "x" })).status).toBe(401);
  const window = "orderby=id&order=asc&per_page=2&offset=1";
  const res = await get(`shop/wp-json/wc/v3/products?${window}`, KEY);
  expect([res.headers.get("x-wp-total"), res.headers.get("x-wp-totalpages")]).toEqual(["15", "8"]);
  expect(await ids(res)).toEqual([110, 120]);
  expect((await get("shop/wp-json/wc/v3/products?per_page=101", KEY)).status).toBe(400);
});

test("a key without a right is told apart from a wrong one", async () => {
  expect((await get("shop/wp-json/wc/v3/orders", LIMITED_KEY)).status).toBe(403);
  expect((await get("shop/wp-json/wc/v3/products", LIMITED_KEY)).status).toBe(200);
});

test("visitors see public pages only, a login also drafts and menus", async () => {
  const pages = "shop/wp-json/wp/v2/pages?per_page=100&status=publish,draft,private";
  const visitor = (await (await get(pages)).json()) as Record<string, unknown>[];
  expect(visitor.map((p) => p.id)).not.toContain(732);
  expect(JSON.stringify(visitor)).not.toMatch(/Sleva 20|heslo/);
  expect(await ids(await get(pages, LOGIN))).toContain(732);
  expect((await get("shop/wp-json/wp/v2/menu-locations")).status).toBe(401);
  expect((await get("shop/wp-json/wp/v2/menu-locations", LOGIN)).status).toBe(200);
});

test("the other shops fail the way real ones do", async () => {
  expect((await get("plain/wp-json/wc/v3/products", KEY)).status).toBe(404);
  expect((await get("plain/?rest_route=/wc/v3/products", KEY)).status).toBe(200);
  const firewall = await get("firewall/wp-json/wc/v3/products", KEY);
  expect([firewall.status, await firewall.text()]).toEqual([
    200,
    expect.stringContaining("<title>"),
  ]);
  const moved = await get("moved/wp-json/wc/v3/products", KEY);
  expect(moved.headers.get("location")).toMatch(/\/woo\/shop\/wp-json\/wc\/v3\/products$/);
  const busy: Response[] = [];
  for (let i = 0; i < 10; i++) busy.push(await get("busy/wp-json/wc/v3/orders", KEY));
  const refused = busy.filter((r) => r.status === 429);
  expect(refused.map((r) => r.headers.get("retry-after"))).toEqual(["2"]);
});

test("the big shop has a thousand products with variations of their own", async () => {
  const last = "wp-json/wc/v3/products?orderby=id&per_page=100&page=10";
  const res = await get(`big/${last}`, KEY);
  expect(res.headers.get("x-wp-total")).toBe("1000");
  expect((await ids(res)).at(-1)).toBe(10_000);
  expect(await ids(await get("big/wp-json/wc/v3/products/100/variations", KEY))).toEqual([
    101, 102, 103,
  ]);
});

test("a shop of one's own can change", async () => {
  const change = (shop: string, body: object) =>
    app.request(`/woo/${shop}/entity`, { method: "PUT", body: JSON.stringify(body) });
  const entity = { id: 131, name: "Taška na léto" };
  expect((await change("shop", { route: "/wc/v3/products", entity })).status).toBe(400);
  expect((await change("shop-a", { route: "/wc/v3/products", entity })).status).toBe(200);
  const names = async (shop: string) => {
    const res = await get(`${shop}/wp-json/wc/v3/products?per_page=100`, KEY);
    return ((await res.json()) as { name: string }[]).map((p) => p.name);
  };
  expect(await names("shop-a")).toContain("Taška na léto");
  expect(await names("shop-b")).not.toContain("Taška na léto");
});

test("pictures of the products are there", async () => {
  const res = await get("shop/wp-json/wc/v3/products?per_page=100", KEY);
  const products = (await res.json()) as { images: { src: string }[] }[];
  const src = products.flatMap((p) => p.images)[0]?.src ?? "";
  const image = await app.request(new URL(src).pathname);
  expect([image.status, image.headers.get("content-type")]).toEqual([200, "image/jpeg"]);
});
