import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterAll, beforeAll, beforeEach, describe, expect, test } from "vitest";
import { createGateway, type Gateway } from "../src/gateway.ts";
import { StaticResolver } from "../src/sites.ts";
import {
  buildArtifact,
  fakeApi,
  ORDER_ID,
  ORDER_LINK,
  platformCheckoutWorker,
  site,
} from "./fixtures.ts";

const OWN = "http://fresh.localhost:8280";
const SEPARATE = "http://demo.localhost:8280";
const ONE_LANGUAGE = "http://one.localhost:8280";
const API = "http://api.test/storefront/v1";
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

const languages = () => [
  ...new Set(api.calls.filter((c) => c.url.startsWith(API)).map((c) => c.headers["x-locale"])),
];

beforeAll(async () => {
  const root = await mkdtemp(path.join(tmpdir(), "shop228-language-"));
  const checkout = await buildArtifact(root, "checkout", platformCheckoutWorker, {
    "_checkout/0123456789abcdef/app.js": "1",
  });
  const own = (origin: string) => ({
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
      "demo.localhost": site({ locales: ["cs", "sk"] }),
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
    upstream: api.fn,
    pageTokenSecret: "test-page-token-secret-0123456789abcdef",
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

test("a shop with one language remembers none", async () => {
  const browser = new Browser(ONE_LANGUAGE);
  await browser.startFrom(ONE_LANGUAGE, "/sk/p/tricko");
  expect([...(browser.jars.get("one.localhost:8280")?.keys() ?? [])]).toEqual([
    "cart",
    "__Host-Http-cart",
  ]);
  expect(languages()).toEqual(["cs"]);
});
