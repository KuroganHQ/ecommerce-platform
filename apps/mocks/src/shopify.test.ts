import { readdirSync, readFileSync } from "node:fs";
import { parse } from "graphql";
import { beforeEach, expect, test } from "vitest";
import { app } from "./app.ts";
import { CLIENT, costOf, SCOPES, SECRET, TOKEN, VERSION } from "./shopify.ts";
import { ENTITIES, SHOWROOM, WAREHOUSE } from "./shopify-shop.ts";

const ROOT = new URL("../../../", import.meta.url);
const QUERIES = new URL("crates/commerce/src/moving/shopify/queries/", ROOT);
const operations = readdirSync(QUERIES).map((f) => f.replace(".graphql", ""));
const text = (name: string) => readFileSync(new URL(`${name}.graphql`, QUERIES), "utf8");

interface Said {
  data: Record<string, { nodes?: { id: string }[] }> | null;
  errors?: { message: string; extensions: { code: string } }[];
  extensions: {
    cost: {
      requestedQueryCost: number;
      actualQueryCost: number;
      throttleStatus: { currentlyAvailable: number };
    };
  };
}

const ask = (name: string, variables: object = {}, token = TOKEN, version = VERSION) =>
  app.request(`/shopify/juniper/admin/api/${version}/graphql.json`, {
    method: "POST",
    headers: { "content-type": "application/json", "x-shopify-access-token": token },
    body: JSON.stringify({ query: text(name), variables }),
  });
const said = async (name: string, variables: object = {}) =>
  (await (await ask(name, variables)).json()) as Said;
const state = (change: object) =>
  app.request("/shopify/juniper/state", { method: "PUT", body: JSON.stringify(change) });
const grant = (change: object = {}) =>
  app.request("/shopify/juniper/admin/oauth/access_token", {
    method: "POST",
    body: new URLSearchParams({
      grant_type: "client_credentials",
      client_id: CLIENT,
      client_secret: SECRET,
      ...change,
    }),
  });

beforeEach(async () => {
  await app.request("/shopify/juniper/state", { method: "DELETE" });
});

const START = { range: null, first: true };
const ids = (list: { id: string }[]) => list.map((e) => e.id);
const cursor = (n: number) => Buffer.from(String(n)).toString("base64url");
const variants = ENTITIES.products.flatMap((p) => p.variants as { id: string }[]);
const english = (list: { id: string }[]) => ({ ids: ids(list), locale: "en" });
const CASES: Record<string, object[]> = {
  Setup: [{}],
  Access: [{}],
  Places: [{}],
  Collections: [START],
  Products: [START],
  ProductVariants: [{ id: "gid://shopify/Product/101", after: cursor(4) }],
  ProductMedia: [{ id: "gid://shopify/Product/101", after: cursor(1) }],
  ProductCollections: [{ id: "gid://shopify/Product/101", after: cursor(0) }],
  Stock: [WAREHOUSE, SHOWROOM].map((place) => ({
    ids: ids(variants).filter((id) => !id.endsWith("/209")),
    place,
  })),
  Customers: [START],
  Marketing: [START],
  Orders: [START],
  OrderLines: [{ id: "gid://shopify/Order/7004", after: cursor(7) }],
  Pages: [{ range: null }],
  Articles: [{ range: null }],
  Menus: [{}],
  Discounts: [START, { range: "id:>=821", first: false }],
  Redirects: [START],
  Blogs: [{}],
  Translations: [
    english(ENTITIES.collections),
    english(ENTITIES.products.filter((p) => !p.isGiftCard)),
    english(ENTITIES.pages),
    english(ENTITIES.articles),
  ],
};

test("every query of the reader has a recorded answer for its Rust tests", async () => {
  expect(Object.keys(CASES).sort()).toEqual(operations.sort());
  for (const [name, asked] of Object.entries(CASES)) {
    const answers = [];
    for (const variables of asked) {
      const { data, errors } = await said(name, variables);
      expect(errors, name).toBeUndefined();
      answers.push({ variables, data });
    }
    await expect(`${JSON.stringify(answers, null, 2)}\n`).toMatchFileSnapshot(
      new URL(`fixtures/shopify/answers/${name}.json`, ROOT).pathname,
    );
  }
});

test("no query costs more than Shopify allows for one", () => {
  const many = { ids: Array.from({ length: 250 }, (_, n) => String(n)) };
  const costs = Object.fromEntries(operations.map((n) => [n, costOf(parse(text(n)), many)]));
  for (const [name, cost] of Object.entries(costs)) expect(cost, name).toBeLessThanOrEqual(1000);
});

test("ranges of ids follow each other until the last product", async () => {
  await state({ products: 1000, maximum: 1_000_000 });
  const seen = new Set<string>();
  let range: string | null = null;
  do {
    const { data } = await said("Products", { range, first: false });
    const page = data?.page as { nodes: { id: string }[]; pageInfo: { hasNextPage: boolean } };
    for (const p of page.nodes) seen.add(p.id);
    const last = Number(page.nodes.at(-1)?.id.split("/").at(-1));
    range = page.pageInfo.hasNextPage ? `id:>=${last + 1}` : null;
  } while (range);
  expect(seen.size).toBe(1000 + ENTITIES.products.length);
});

test("an app gets a token that works until it expires", async () => {
  const { access_token, scope, expires_in } = (await (await grant()).json()) as Record<
    string,
    string
  >;
  expect([scope, expires_in]).toEqual([SCOPES.join(","), 86_399]);
  expect((await ask("Setup", {}, access_token)).status).toBe(200);
  await state({ expire: true });
  expect((await ask("Setup", {}, access_token)).status).toBe(401);
  for (const [change, error] of [
    [{ client_id: "other" }, "application_cannot_be_found"],
    [{ client_secret: "other" }, "invalid_client"],
  ] as const) {
    const refused = await grant(change);
    expect([refused.status, ((await refused.json()) as { error: string }).error]).toEqual([
      400,
      error,
    ]);
  }
  await state({ grant: "app_not_installed" });
  expect((await grant()).status).toBe(400);
});

test("a missing scope and refused customer data are errors in a 200 answer", async () => {
  await state({ scopes: SCOPES.filter((s) => s !== "read_orders") });
  const orders = await said("Orders", START);
  expect(orders.errors?.[0]?.message).toContain("`read_orders` access scope");
  await state({ scopes: SCOPES, customerData: "refused" });
  expect((await said("Customers", START)).errors?.[0]?.extensions.code).toBe("ACCESS_DENIED");
  await state({ customerData: "fields" });
  const fields = await said("Customers", START);
  expect(fields.errors?.[0]?.message).toMatch(/not approved to use the \w+ field/);
  await state({ customerData: "blank" });
  const blank = await said("Marketing", START);
  expect(blank.errors).toBeUndefined();
  expect(JSON.stringify(blank.data)).not.toContain("@example.com");
});

test("orders older than 60 days need their own scope", async () => {
  await state({ scopes: SCOPES.filter((s) => s !== "read_all_orders") });
  const { data } = await said("Orders", START);
  expect(data?.page?.nodes?.[0]).toMatchObject({ name: "#1003" });
});

test("an empty bucket throttles and fills again", async () => {
  await state({ maximum: 700, rate: 50 });
  const first = await said("Products", START);
  expect(first.extensions.cost.actualQueryCost).toBeLessThan(
    first.extensions.cost.requestedQueryCost,
  );
  const refused = await said("Products", START);
  expect(refused.errors?.[0]?.extensions.code).toBe("THROTTLED");
  expect(refused.extensions.cost.throttleStatus.currentlyAvailable).toBeLessThan(
    refused.extensions.cost.requestedQueryCost,
  );
});

test("a version that is gone is answered by another one", async () => {
  expect((await ask("Setup", {}, TOKEN, "2024-01")).headers.get("x-shopify-api-version")).toBe(
    "2026-01",
  );
});

test("a week later there is something new and something changed", async () => {
  const names = async () => {
    const { data } = await said("Products", START);
    const products = (data?.page?.nodes ?? []) as unknown as { title: string }[];
    return products.map((p) => p.title);
  };
  const before = await names();
  await state({ later: true });
  const after = await names();
  expect(after.filter((n) => !before.includes(n))).toEqual(["Tričko Basic 2027", "Ponožky"]);
});
