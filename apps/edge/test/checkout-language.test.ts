import { createHmac } from "node:crypto";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterAll, beforeAll, beforeEach, describe, expect, test } from "vitest";
import { createGateway, type Gateway } from "../src/gateway.ts";
import { StaticResolver } from "../src/sites.ts";
import {
  buildArtifact,
  fakeApi,
  LINK_GRANT,
  ORDER_ID,
  ORDER_LINK,
  platformCheckoutWorker,
  site,
} from "./fixtures.ts";

const OWN = "http://fresh.localhost:8280";
const SEPARATE = "http://demo.localhost:8280";
const ONE_LANGUAGE = "http://one.localhost:8280";
const API = "http://api.test/storefront/v1";
const PAGE_TOKEN_SECRET = "test-page-token-secret-0123456789abcdef";
const CART_LINK = "7d".repeat(32);
const NAVIGATE = {
  "sec-fetch-site": "same-origin",
  "sec-fetch-mode": "navigate",
  "sec-fetch-dest": "document",
};

let api: ReturnType<typeof fakeApi>;
let gw: Gateway;

class Browser {
  readonly jars = new Map<string, Map<string, string>>();

  constructor(shop: string) {
    this.jars.set(new URL(shop).host, new Map([["cart", "carttoken_00000000000000000001"]]));
  }

  async send(url: string, init: RequestInit = {}): Promise<Response> {
    const { host } = new URL(url);
    const jar = this.jars.get(host) ?? new Map<string, string>();
    this.jars.set(host, jar);
    const parent = this.jars.get(host.replace(/^checkout\./, "")) ?? new Map<string, string>();
    const cookie = [...new Map([...parent, ...jar])].map(([k, v]) => `${k}=${v}`).join("; ");
    const res = await gw.fetch(
      new Request(url, {
        ...init,
        headers: { host, ...NAVIGATE, cookie, ...(init.headers as Record<string, string>) },
      }),
    );
    for (const set of res.headers.getSetCookie()) {
      const [, name = "", value = ""] = /^([^=]+)=([^;]*)/.exec(set) ?? [];
      if (/max-age=0/i.test(set)) jar.delete(name);
      else jar.set(name, value);
    }
    return res;
  }

  async open(url: string, init?: RequestInit): Promise<string> {
    let at = url;
    let res = await this.send(at, init);
    for (let hops = 0; res.status === 303 && hops < 5; hops++) {
      at = new URL(res.headers.get("location") ?? "", at).href;
      res = await this.send(at);
    }
    expect(res.status, at).toBe(200);
    return at;
  }

  startFrom(shop: string, page: string | null, query = ""): Promise<string> {
    return this.open(`${shop}/_p/checkout/start${query}`, {
      method: "POST",
      body: "",
      headers: {
        origin: shop,
        "content-type": "application/x-www-form-urlencoded",
        ...(page === null ? {} : { referer: `${shop}${page}` }),
      },
    });
  }
}

async function withCartLinks(req: Request): Promise<Response> {
  const p = new URL(req.url).pathname.replace("/storefront/v1", "");
  const base =
    req.headers.get("x-shop-origin") === OWN ? OWN : "http://checkout.demo.localhost:8280";
  const body = await req.clone().text();
  const answer = await api.fn(req);
  if (p === "/cart/link")
    return Response.json({
      url: `${base}/restore-cart?token=${CART_LINK}`,
      expires_at: "2026-12-28T11:00:00Z",
    });
  if (p === "/link-grants" && body.includes("restore_cart"))
    return Response.json(
      { resource: { kind: "restore_cart" } },
      { status: 201, headers: { "x-link-grant": LINK_GRANT } },
    );
  if (p === "/link-grants/restore-cart" || p === "/flows/restore-cart")
    return Response.json({ cart_token: "8e".repeat(32) });
  return answer;
}

const languages = () => [
  ...new Set(api.calls.filter((c) => c.url.startsWith(API)).map((c) => c.headers["x-locale"])),
];

beforeAll(async () => {
  const root = await mkdtemp(path.join(tmpdir(), "shop228-language-"));
  const checkout = await buildArtifact(root, "checkout", platformCheckoutWorker, {
    "_checkout/0123456789abcdef/app.js": "1",
  });
  const assisted = { theme_artifact: "a".repeat(32), assistant_access: true };
  const own = (origin: string) => ({
    ...assisted,
    checkout_origins: [
      { origin, mode: "same_origin" as const, mode_generation: 1, checkout_origin: origin },
    ],
  });
  api = fakeApi();
  gw = createGateway({
    artifactRoot: root,
    resolver: new StaticResolver({
      "fresh.localhost": site({
        tenant_id: "t-fresh",
        shop_host: "fresh.localhost",
        locales: ["cs", "sk"],
        ...own(OWN),
      }),
      "demo.localhost": site({ locales: ["cs", "sk"], ...assisted }),
      "one.localhost": site({
        tenant_id: "t-one",
        shop_host: "one.localhost",
        ...own(ONE_LANGUAGE),
      }),
    }),
    checkoutArtifact: checkout.id,
    apiOrigin: "http://api.test",
    mediaOrigin: "http://media.test",
    scheme: "http",
    purgeToken: "purge-token-0123456789abcdef",
    upstream: withCartLinks,
    pageTokenSecret: PAGE_TOKEN_SECRET,
  });
});

beforeEach(() => {
  api.calls.length = 0;
});

afterAll(async () => {
  await gw?.dispose();
});

describe.each([
  ["the shop's own address", OWN, `${OWN}/checkout`, `${OWN}/o/${ORDER_ID}`],
  [
    "the separate checkout address",
    SEPARATE,
    "http://checkout.demo.localhost:8280/",
    `http://checkout.demo.localhost:8280/o/${ORDER_LINK}`,
  ],
])("the checkout on %s speaks the language the shopper read (SHOP-228)", (_, shop, page, order) => {
  test("from a page in the market's second language to the order", async () => {
    const browser = new Browser(shop);
    expect(await browser.startFrom(shop, "/sk/p/tricko?size=m")).toBe(page);
    await browser.open(order);
    expect(languages()).toEqual(["sk"]);
  });

  test.each([
    ["the main language", "/p/tricko"],
    ["a language the market does not have", "/de/p/tricko"],
    ["no page address", null],
  ])("from %s it is in the main one", async (_, from) => {
    const browser = new Browser(shop);
    await browser.startFrom(shop, from);
    await browser.open(order);
    expect(languages()).toEqual(["cs"]);
  });

  test("a later checkout from the main language replaces the second one", async () => {
    const browser = new Browser(shop);
    await browser.startFrom(shop, "/sk");
    browser.jars.get(new URL(shop).host)?.set("cart", "carttoken_00000000000000000002");
    api.calls.length = 0;
    await browser.startFrom(shop, "/p/tricko");
    expect(languages()).toEqual(["cs"]);
  });
});

test("a checkout restarted from its own page keeps the language", async () => {
  const browser = new Browser(OWN);
  await browser.startFrom(OWN, "/", "?lang=sk");
  expect(languages()).toEqual(["sk"]);

  api.calls.length = 0;
  await browser.startFrom(OWN, "/", "?lang=de");
  expect(languages()).toEqual(["cs"]);
});

describe("an order link opens the order in its language on any device (SHOP-228)", () => {
  test.each([
    ["the shop's own address", OWN],
    ["the separate checkout address", "http://checkout.demo.localhost:8280"],
  ])("on %s", async (_, origin) => {
    const order = `${origin}/o/${ORDER_LINK}`;
    const browser = new Browser(origin);
    await browser.open(`${order}?lang=sk`);
    expect(languages()).toEqual(["sk"]);

    api.calls.length = 0;
    await browser.open(`${order}?lang=de`);
    expect(languages()).toEqual(["cs"]);

    api.calls.length = 0;
    await new Browser(origin).open(order);
    expect(languages()).toEqual(["cs"]);
  });
});

describe("an assistant's cart opens in the language of the assistant's address (SHOP-284)", () => {
  test.each([
    ["the shop's own address", OWN, OWN, "/restore-cart", `${OWN}/checkout`],
    [
      "the separate checkout address",
      SEPARATE,
      "http://checkout.demo.localhost:8280",
      "/_p/flows/restore-cart",
      "http://checkout.demo.localhost:8280/",
    ],
  ])("on %s", async (_, shop, checkout, form, page) => {
    const asked = await gw.fetch(
      new Request(`${shop}/sk/_p/mcp`, {
        method: "POST",
        headers: {
          host: new URL(shop).host,
          "content-type": "application/json",
          accept: "application/json, text/event-stream",
        },
        body: JSON.stringify({
          jsonrpc: "2.0",
          id: 1,
          method: "tools/call",
          params: { name: "create_checkout_link", arguments: { cart_id: "ca".repeat(32) } },
        }),
      }),
    );
    const link = /http[^"\\]+restore-cart[^"\\]+/.exec(await asked.text())?.[0] ?? "";
    expect(link).toMatch(`${checkout}/restore-cart?token=`);

    const browser = new Browser(checkout);
    await browser.open(link);
    const pageToken = createHmac("sha256", PAGE_TOKEN_SECRET)
      .update(`pt1|${new URL(checkout).host}|${LINK_GRANT}`)
      .digest("base64url");
    const at = await browser.open(`${checkout}${form}`, {
      method: "POST",
      body: new URLSearchParams(
        checkout === shop ? { _pt: pageToken } : { token: CART_LINK },
      ).toString(),
      headers: { origin: checkout, "content-type": "application/x-www-form-urlencoded" },
    });
    expect(at).toBe(page);
    expect(languages()).toEqual(["sk"]);
  });
});

test("a shop with one language remembers none", async () => {
  const browser = new Browser(ONE_LANGUAGE);
  await browser.startFrom(ONE_LANGUAGE, "/sk/p/tricko");
  expect([...(browser.jars.get("one.localhost:8280")?.keys() ?? [])]).toEqual([
    "cart",
    "__Host-Http-cart",
  ]);
  expect(languages()).toEqual(["cs"]);
});
