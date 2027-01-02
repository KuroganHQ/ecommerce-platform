import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import {
  buildSchema,
  type DocumentNode,
  execute,
  GraphQLError,
  type GraphQLFieldResolver,
  getNamedType,
  getOperationAST,
  isCompositeType,
  isInterfaceType,
  isObjectType,
  isUnionType,
  Kind,
  parse,
  type SelectionSetNode,
  validate,
} from "graphql";
import type { Context, Hono } from "hono";
import {
  ENTITIES,
  type Entity,
  generated,
  LATER,
  LOCALES,
  LOCATIONS,
  SHOP,
} from "./shopify-shop.ts";

const SDL = readFileSync(
  new URL("../../../fixtures/shopify/schema.graphql", import.meta.url),
  "utf8",
);
const schema = buildSchema(SDL, { assumeValid: true });
export const VERSION = /\d{4}-\d{2}/.exec(SDL)?.[0] ?? "";
export const CLIENT = "local-shopify-client";
export const SECRET = "local-shopify-secret";
export const TOKEN = "shpat_local";
const TOKEN_SECONDS = 86_399;
const MAX_COST = 1000;

const SCOPE_OF: Record<string, string> = {
  products: "read_products",
  product: "read_products",
  productsCount: "read_products",
  nodes: "read_products",
  inventoryItem: "read_inventory",
  collections: "read_products",
  collectionsCount: "read_products",
  resourcePublicationsCount: "read_publications",
  locations: "read_locations",
  inventoryLevel: "read_locations",
  customers: "read_customers",
  customersCount: "read_customers",
  orders: "read_orders",
  order: "read_orders",
  ordersCount: "read_orders",
  pages: "read_content",
  pagesCount: "read_content",
  articles: "read_content",
  blogs: "read_content",
  menus: "read_online_store_navigation",
  urlRedirects: "read_online_store_navigation",
  urlRedirectsCount: "read_online_store_navigation",
  discountNodes: "read_discounts",
  discountNodesCount: "read_discounts",
  translatableResourcesByIds: "read_translations",
  shopLocales: "read_locales",
};
export const SCOPES = [...new Set(Object.values(SCOPE_OF)), "read_all_orders"].sort();
const PERSONAL: Record<string, string[]> = {
  Customer: ["firstName", "lastName", "defaultEmailAddress", "defaultPhoneNumber"],
  MailingAddress: ["name", "address1", "address2", "zip", "phone"],
  Order: ["email", "phone"],
};

interface State {
  scopes: string[];
  /** Protected customer data: granted, refused as a whole, refused per field, or silently emptied. */
  customerData: "granted" | "refused" | "fields" | "blank";
  grant: "ok" | "app_not_installed" | "shop_not_permitted";
  products: number;
  /** The shop as it is a week later. */
  later: boolean;
  maximum: number;
  rate: number;
  status: number;
}
interface Shop extends State {
  tokens: Map<string, number>;
  available: number;
  at: number;
  made: Entity[];
}
const START: State = {
  scopes: SCOPES,
  customerData: "granted",
  grant: "ok",
  products: 0,
  later: false,
  maximum: 2000,
  rate: 100,
  status: 200,
};
const shops = new Map<string, Shop>();
const MAX_SHOPS = 100;
const MAX_GENERATED = 20_000;

function shopOf(name: string): Shop {
  const known = shops.get(name);
  if (known) return known;
  if (shops.size >= MAX_SHOPS) shops.clear();
  const shop = { ...START, tokens: new Map(), available: START.maximum, at: Date.now(), made: [] };
  shops.set(name, shop);
  return shop;
}

const denied = (field: string, scope: string) =>
  new GraphQLError(
    `Access denied for ${field} field. Required access: \`${scope}\` access scope.`,
    { extensions: { code: "ACCESS_DENIED", requiredAccess: `\`${scope}\` access scope.` } },
  );

function connection(items: unknown[], first: number, after?: string | null) {
  const start = after ? Number(Buffer.from(after, "base64url").toString()) + 1 : 0;
  const nodes = items.slice(start, start + first);
  const last = start + nodes.length - 1;
  return {
    nodes,
    pageInfo: {
      hasNextPage: last + 1 < items.length,
      endCursor: nodes.length ? Buffer.from(String(last)).toString("base64url") : null,
    },
  };
}

const resolve: GraphQLFieldResolver<Record<string, unknown>, Shop> = (source, args, shop, info) => {
  const { fieldName } = info;
  const parent = info.parentType.name;
  const scope = SCOPE_OF[fieldName];
  if (scope && !shop.scopes.includes(scope)) throw denied(fieldName, scope);
  if (PERSONAL[parent]?.includes(fieldName)) {
    if (shop.customerData === "blank") return null;
    if (shop.customerData === "fields")
      throw new GraphQLError(`This app is not approved to use the ${fieldName} field.`, {
        extensions: { code: "ACCESS_DENIED" },
      });
  }
  if (
    shop.customerData === "refused" &&
    parent === "QueryRoot" &&
    /^(customer|order)s?$/.test(fieldName)
  )
    throw new GraphQLError(
      `This app is not approved to access the ${fieldName === "customers" ? "Customer" : "Order"} object.`,
      { extensions: { code: "ACCESS_DENIED" } },
    );
  if (parent === "InventoryItem" && fieldName === "inventoryLevel") {
    const quantity = (source.levels as Record<string, number>)[args.locationId];
    return quantity === undefined ? null : { quantities: [{ name: "available", quantity }] };
  }
  if (fieldName === "translations")
    return (source.translations as Record<string, unknown[]>)?.[args.locale] ?? [];
  if (fieldName === "metafield") return source[args.key] ?? null;
  const value = source[fieldName];
  if (typeof value === "function") return value(args, shop);
  if (Array.isArray(value) && getNamedType(info.returnType).name.endsWith("Connection")) {
    const [, sign, bound] = /^id:([<>]=)(\d+)$/.exec(args.query ?? "") ?? [];
    const number = (e: Entity) => Number(e.id.split("/").at(-1));
    const within = (e: Entity) =>
      sign === "<=" ? number(e) <= Number(bound) : number(e) >= Number(bound);
    const list = sign ? value.filter(within) : value;
    return connection(args.reverse ? list.toReversed() : list, args.first ?? 50, args.after);
  }
  return Array.isArray(value) && args.first ? value.slice(0, args.first) : value;
};

function root(shop: Shop): Record<string, unknown> {
  const now = shop.later ? LATER : ENTITIES;
  const products = [...now.products, ...shop.made];
  const orders = now.orders.filter((o) => shop.scopes.includes("read_all_orders") || !o.old);
  const all = [...products, ...now.collections, ...now.pages, ...now.articles];
  const count = (n: number) => ({ count: n, precision: "EXACT" });
  const byId = (list: Entity[]) => (args: { id: string }) => list.find((e) => e.id === args.id);
  return {
    shop: SHOP,
    shopLocales: LOCALES,
    locations: LOCATIONS,
    currentAppInstallation: { accessScopes: shop.scopes.map((handle) => ({ handle })) },
    products,
    productsCount: count(products.length),
    product: byId(products),
    collections: now.collections,
    collectionsCount: count(now.collections.length),
    customers: now.customers,
    customersCount: count(now.customers.length),
    orders,
    ordersCount: count(orders.length),
    order: byId(orders),
    pages: now.pages,
    pagesCount: count(now.pages.length),
    articles: now.articles,
    blogs: now.articles.map((a) => a.blog),
    menus: now.menus,
    discountNodes: now.discounts,
    discountNodesCount: count(now.discounts.length),
    urlRedirects: now.redirects,
    urlRedirectsCount: count(now.redirects.length),
    nodes: ({ ids }: { ids: string[] }) => {
      const variants = products.flatMap((p) => p.variants as Entity[]);
      return ids.map((id) => variants.find((v) => v.id === id) ?? null);
    },
    translatableResourcesByIds: (args: { resourceIds: string[]; first: number }) =>
      connection(
        all
          .filter((e) => args.resourceIds.includes(e.id))
          .map((e) => ({ resourceId: e.id, translations: e.translations })),
        args.first,
      ),
  };
}

/** One point for an object, two and its items for a connection, nothing for a scalar. */
export function costOf(document: DocumentNode, variables: Record<string, unknown>): number {
  const fragments = new Map(
    document.definitions.flatMap((d) =>
      d.kind === Kind.FRAGMENT_DEFINITION ? [[d.name.value, d] as const] : [],
    ),
  );
  const walk = (set: SelectionSetNode, typeName: string): number => {
    const type = schema.getType(typeName);
    let sum = 0;
    let widest = 0;
    for (const s of set.selections) {
      if (s.kind === Kind.FIELD) {
        const field =
          isObjectType(type) || isInterfaceType(type) ? type.getFields()[s.name.value] : undefined;
        const named = field && getNamedType(field.type);
        if (!s.selectionSet || !named || !isCompositeType(named) || named.name === "PageInfo")
          continue;
        const inside = walk(s.selectionSet, named.name);
        const first = s.arguments?.find((a) => a.name.value === "first")?.value;
        const times = first?.kind === Kind.INT ? Number(first.value) : 1;
        if (named.name.endsWith("Connection")) sum += 2 + times * inside;
        else if (s.name.value === "nodes" && typeName.endsWith("Connection")) sum += 1 + inside;
        else {
          const ids = s.arguments?.find((a) => a.name.value === "ids")?.value;
          const list = ids?.kind === Kind.VARIABLE ? variables[ids.name.value] : null;
          sum += (Array.isArray(list) ? list.length : times) * (1 + inside);
        }
      } else {
        const part = s.kind === Kind.FRAGMENT_SPREAD ? fragments.get(s.name.value) : s;
        const on = part?.typeCondition?.name.value ?? typeName;
        const inside = part ? walk(part.selectionSet, on) : 0;
        if (isUnionType(type)) widest = Math.max(widest, inside);
        else sum += inside;
      }
    }
    return sum + widest;
  };
  const operation = getOperationAST(document);
  return operation ? walk(operation.selectionSet, "QueryRoot") : 0;
}

function spent(value: unknown): number {
  if (Array.isArray(value)) return value.reduce((sum: number, v) => sum + spent(v), 0);
  if (!value || typeof value !== "object") return 0;
  if ("hasNextPage" in value) return 0;
  return 1 + Object.values(value).reduce((sum: number, v) => sum + spent(v), 0);
}

async function answer(c: Context, shop: Shop) {
  const body = (await c.req.json().catch(() => null)) as {
    query?: string;
    variables?: Record<string, unknown>;
  } | null;
  if (!body?.query) return c.json({ errors: [{ message: "A query is required" }] }, 400);
  const document = parse(body.query);
  const mistakes = validate(schema, document);
  if (mistakes.length) return c.json({ errors: mistakes });
  const variables = body.variables ?? {};
  const requestedQueryCost = costOf(document, variables);
  const now = Date.now();
  shop.available = Math.min(shop.maximum, shop.available + ((now - shop.at) / 1000) * shop.rate);
  shop.at = now;
  const cost = (actualQueryCost: number | null) => ({
    cost: {
      requestedQueryCost,
      actualQueryCost,
      throttleStatus: {
        maximumAvailable: shop.maximum,
        currentlyAvailable: Math.floor(shop.available),
        restoreRate: shop.rate,
      },
    },
  });
  if (requestedQueryCost > MAX_COST)
    return c.json({
      errors: [
        {
          message: `Query cost is ${requestedQueryCost}, which exceeds the single query max cost limit (${MAX_COST}).`,
          extensions: { code: "MAX_COST_EXCEEDED", cost: requestedQueryCost, maxCost: MAX_COST },
        },
      ],
    });
  if (requestedQueryCost > shop.available)
    return c.json({
      errors: [{ message: "Throttled", extensions: { code: "THROTTLED" } }],
      extensions: cost(null),
    });
  const result = await execute({
    schema,
    document,
    rootValue: root(shop),
    contextValue: shop,
    variableValues: variables,
    fieldResolver: resolve as GraphQLFieldResolver<unknown, unknown>,
  });
  const actual = Math.min(spent(result.data) - 1, requestedQueryCost);
  shop.available -= actual;
  return c.json({ ...result, extensions: cost(actual) });
}

export function shopifyRoutes(app: Hono) {
  app.put("/shopify/test/:shop", async (c) => {
    const change = (await c.req.json()) as Partial<State> & { expire?: boolean };
    const shop = shopOf(c.req.param("shop"));
    for (const key of Object.keys(START) as (keyof State)[])
      if (change[key] !== undefined) Object.assign(shop, { [key]: change[key] });
    if (change.maximum !== undefined) shop.available = change.maximum;
    if (change.products !== undefined)
      shop.made = generated(Math.min(change.products, MAX_GENERATED));
    if (change.expire) shop.tokens.clear();
    return c.body(null, 204);
  });
  app.delete("/shopify/test/:shop", (c) => {
    shops.delete(c.req.param("shop"));
    return c.body(null, 204);
  });

  app.post("/shopify/:shop/admin/oauth/access_token", async (c) => {
    const shop = shopOf(c.req.param("shop"));
    const form = await c.req.parseBody();
    const no = (error: string) => c.json({ error, error_description: error }, 400);
    if (form.grant_type !== "client_credentials") return no("unsupported_grant_type");
    if (form.client_id !== CLIENT) return no("application_cannot_be_found");
    if (form.client_secret !== SECRET) return no("invalid_client");
    if (shop.grant !== "ok") return no(shop.grant);
    const token = `shpat_${randomUUID()}`;
    shop.tokens.set(token, Date.now() + TOKEN_SECONDS * 1000);
    return c.json({
      access_token: token,
      scope: shop.scopes.join(","),
      expires_in: TOKEN_SECONDS,
    });
  });

  app.post("/shopify/:shop/admin/api/:version/graphql.json", (c) => {
    const shop = shopOf(c.req.param("shop"));
    c.header("X-Shopify-API-Version", c.req.param("version") === VERSION ? VERSION : "2026-01");
    if (shop.status !== 200) return c.json({ errors: "Unavailable Shop" }, shop.status as 402);
    const token = c.req.header("x-shopify-access-token") ?? "";
    if (token !== TOKEN && (shop.tokens.get(token) ?? 0) < Date.now())
      return c.json(
        { errors: "[API] Invalid API key or access token (unrecognized login or wrong password)" },
        401,
      );
    return answer(c, shop);
  });
}
