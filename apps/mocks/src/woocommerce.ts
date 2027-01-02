import { readFileSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { setTimeout as sleep } from "node:timers/promises";
import type { Context, Hono } from "hono";

/**
 * Old WooCommerce shops to move from, at `http://mocks:4010/woo/<shop>`. Paging, keys and refusals
 * follow the controllers of WooCommerce and WordPress; the data is `fixtures/woocommerce/rest.json`.
 *
 * - `shop`; `plain` has no permalinks (`?rest_route=` only); `big` has 1,000 products;
 * - `slow` answers after a second; `busy` refuses every tenth request with 429;
 *   `firewall` answers with a web page; `moved` sends everybody to `shop`;
 *   `silent` lets everybody wait for two minutes.
 * - `shop-<anything>` is a shop of your own: `PUT /woo/shop-<anything>/entity { route, entity }`
 *   changes or adds one entity of a list.
 */
export const KEY = { user: "ck_read", password: "cs_read" };
/** The key of a user who may not see orders and customers. */
export const LIMITED_KEY = { user: "ck_limited", password: "cs_limited" };
export const LOGIN = { user: "jana", password: "abcd efgh ijkl mnop" };

const SHOPS = new Set(["shop", "plain", "big", "slow", "busy", "firewall", "moved", "silent"]);
const FIXTURES = new URL("../../../fixtures/", import.meta.url);
const DATA = readFileSync(new URL("woocommerce/rest.json", FIXTURES), "utf8");
const BIG = 1000;
const MAX_PAGE = 100;

type Entity = Record<string, unknown> & { id: number | string };
type Data = Record<string, Entity[] | Record<string, unknown>>;

const OWN = /^shop-[a-z0-9-]{1,40}$/;
const MAX_CHANGES = 1000;
const changes: { shop: string; route: string; entity: Entity }[] = [];
let requests = 0;

function changed(shop: string, route: string, all: Entity[]): Entity[] {
  const found = new Map(all.map((v) => [String(v.id), v]));
  for (const c of changes)
    if (c.shop === shop && c.route === route)
      found.set(String(c.entity.id), { ...found.get(String(c.entity.id)), ...c.entity });
  return [...found.values()];
}

function bigProduct(example: Entity, n: number): Entity {
  const isVariable = n % 10 === 0;
  const slug = `vyrobek-${n}`;
  return {
    ...example,
    id: n * 10,
    name: `Výrobek ${n}`,
    slug,
    permalink: String(example.permalink).replace(/[^/]+\/$/, `${slug}/`),
    type: isVariable ? "variable" : "simple",
    sku: `V-${n}`,
    attributes: isVariable
      ? [
          {
            id: 0,
            name: "Velikost",
            position: 0,
            visible: true,
            variation: true,
            options: ["S", "M", "L"],
          },
        ]
      : [],
  };
}

function bigVariations(example: Entity, product: number): Entity[] {
  return ["S", "M", "L"].map((option, i) => ({
    ...example,
    id: product + i + 1,
    sku: `V-${product / 10}-${option}`,
    image: null,
    menu_order: i,
    attributes: [{ id: 0, name: "Velikost", option }],
  }));
}

function find(data: Data, shop: string, route: string) {
  const products = data["/wc/v3/products"] as Entity[];
  const example = products.find((p) => p.id === 131);
  if (shop !== "big" || !example) return data[route];
  if (route === "/wc/v3/products")
    return Array.from({ length: BIG }, (_, i) => bigProduct(example, i + 1));
  const of = /^\/wc\/v3\/products\/(\d+)\/variations$/.exec(route);
  return of ? bigVariations(example, Number(of[1])) : data[route];
}

const refuse = (c: Context, status: 400 | 401 | 403 | 404 | 429, code: string) =>
  c.json({ code, message: "Refused.", data: { status } }, status);

function sentBy(c: Context, who: { user: string; password: string }) {
  const pair = Buffer.from(`${who.user}:${who.password}`).toString("base64");
  return c.req.header("authorization") === `Basic ${pair}`;
}

function list(c: Context, all: Entity[], route: string, isSignedIn: boolean) {
  const q = (name: string) => c.req.query(name);
  const size = Number(q("per_page") ?? 10);
  if (!Number.isInteger(size) || size < 1 || size > MAX_PAGE)
    return refuse(c, 400, "rest_invalid_param");
  const ids = q("include")?.split(",");
  const statuses = ((isSignedIn && q("status")) || "publish").split(",");
  const hasStatus = route === "/wp/v2/pages" || route === "/wp/v2/posts";
  const found = all
    .filter((v) => !ids || ids.includes(String(v.id)))
    .filter((v) => !q("menus") || String(v.menus) === q("menus"))
    .filter((v) => !hasStatus || statuses.includes(String(v.status)))
    .map((v) => ((isSignedIn && q("context") === "edit") || !hasStatus ? v : asVisitor(v)));
  if (q("orderby") === "id") found.sort((a, b) => Number(a.id) - Number(b.id));
  const from = Number(q("offset") ?? (Number(q("page") ?? 1) - 1) * size);
  c.header("X-WP-Total", String(found.length));
  c.header("X-WP-TotalPages", String(Math.ceil(found.length / size)));
  const fields = q("_fields")?.split(",");
  const shown = (v: Entity) =>
    fields ? Object.fromEntries(Object.entries(v).filter(([key]) => fields.includes(key))) : v;
  return c.json(found.slice(from, from + size).map(shown));
}

function asVisitor({ password: _, ...page }: Entity): Entity {
  const content = page.content as { rendered: string; protected: boolean };
  return { ...page, content: content.protected ? { ...content, rendered: "" } : content } as Entity;
}

async function api(c: Context, shop: string, route: string) {
  const isShop = route.startsWith("/wc/");
  const isLimited = sentBy(c, LIMITED_KEY);
  if (isShop && !isLimited && !sentBy(c, KEY))
    return refuse(c, 401, "woocommerce_rest_authentication_error");
  if (isLimited && /^\/wc\/v3\/(orders|customers)/.test(route))
    return refuse(c, 403, "woocommerce_rest_cannot_view");
  const isSignedIn = sentBy(c, LOGIN);
  if (route.startsWith("/wp/v2/menu") && !isSignedIn) return refuse(c, 401, "rest_cannot_view");
  const self = `${new URL(c.req.url).origin}/woo/${shop}`;
  const data = JSON.parse(DATA.replaceAll("https://obchod.example", self)) as Data;
  const found = find(data, shop, route);
  if (!found) return refuse(c, 404, "rest_no_route");
  return Array.isArray(found)
    ? list(c, changed(shop, route, found), route, isSignedIn)
    : c.json(found);
}

export function woocommerceRoutes(app: Hono) {
  app.get("/woo/:shop/wp-content/uploads/2026/12/:name{[a-z-]+\\.jpg}", async (c) => {
    const file = new URL(`images/demo/${c.req.param("name")}`, FIXTURES);
    const body = await readFile(file).catch(() => null);
    return body ? c.body(body, 200, { "content-type": "image/jpeg" }) : c.text("Not found", 404);
  });

  app.put("/woo/:shop/entity", async (c) => {
    const shop = c.req.param("shop");
    const body = (await c.req.json().catch(() => null)) as {
      route?: unknown;
      entity?: { id?: unknown };
    } | null;
    const isValid = typeof body?.route === "string" && typeof body.entity?.id === "number";
    if (!OWN.test(shop) || !isValid || changes.length >= MAX_CHANGES)
      return c.json({ error: "expected { route, entity: { id: number } }" }, 400);
    changes.push({ shop, route: body.route as string, entity: body.entity as Entity });
    return c.json({ ok: true });
  });

  app.get("/woo/:shop/*", async (c) => {
    const shop = c.req.param("shop");
    const page = (status: 200 | 404) => c.html("<!doctype html><title>Obchod</title>", status);
    if (!SHOPS.has(shop) && !OWN.test(shop)) return page(404);
    if (shop === "firewall") return page(200);
    const { pathname, search, origin } = new URL(c.req.url);
    if (shop === "moved")
      return c.redirect(`${origin}${pathname.replace("/moved", "/shop")}${search}`, 301);
    const path = pathname.slice(`/woo/${shop}`.length);
    const route = shop === "plain" ? c.req.query("rest_route") : path.split("/wp-json")[1];
    if (!route) return page(404);
    if (shop === "slow") await sleep(1000);
    if (shop === "silent") await sleep(120_000);
    requests += 1;
    if (shop === "busy" && requests % 10 === 0) {
      c.header("Retry-After", "2");
      return refuse(c, 429, "too_many_requests");
    }
    return api(c, shop, route);
  });
}
