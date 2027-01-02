import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { createGateway, type Gateway } from "../src/gateway.ts";
import { ApiPreviewResolver, ApiResolver } from "../src/sites.ts";
import { buildArtifact, checkoutWorker, fakeApi, ORDER_LINK, site } from "./fixtures.ts";

const ORDER = "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";
const TOKEN = "7a".repeat(32);
const PREVIEW_TOKEN = `${"a".repeat(32)}.1900000000.${"b".repeat(64)}`;
const NOW = Date.parse("2027-03-01T12:00:00Z");

const themeWorker = `
export default {
  async fetch(request) {
    return new Response("<!doctype html><p>theme " + new URL(request.url).pathname, { headers: { "content-type": "text/html" } });
  },
};
`;

const closed = {
  name: "Kočka & <b>Pes</b>",
  seller: {
    company_name: "Demo s.r.o.",
    company_id: "12345678",
    street: "Dlouhá 1",
    city: "Praha",
    postal_code: "110 00",
    country: "CZ",
    email: "obchod@example.test",
    phone: "+420 777 123 456",
    registry: "",
    returns_address: "",
  },
  legal_pages: [
    { legal_type: "terms", locale: "cs", slug: "obchodni-podminky", title: "Obchodní podmínky" },
    { legal_type: "terms", locale: "en", slug: "terms", title: "Terms" },
    { legal_type: "privacy", locale: "cs", slug: "soukromi", title: "Soukromí" },
    { legal_type: "withdrawal", locale: "de", slug: "widerruf", title: "Widerruf" },
  ],
};

const api = fakeApi();
let gw: Gateway;
let theme: string;
let checkout: string;
let state: { closes_at: string | null; closed: typeof closed | null };
let resolves: number;

const shopOf = (host: string) => {
  const same = host.startsWith("same");
  const origin = `http://${host}:8280`;
  const s = site();
  return {
    hostname: host,
    tenant_id: s.tenant_id,
    market_id: s.market_id,
    default_locale: "cs",
    locales: ["cs", "en"],
    storefront_token: s.storefront_token,
    account_hostname: "shop.accounts.localhost",
    theme_artifact: theme,
    retained_artifacts: [],
    checkout_artifact: checkout,
    checkout_origins: same
      ? [{ origin, mode: "same_origin", mode_generation: 1, checkout_origin: origin }]
      : [],
    ...state,
  };
};

const upstream = async (req: Request) => {
  const url = new URL(req.url);
  if (url.pathname === "/internal/v1/resolve") {
    resolves++;
    const host = url.searchParams.get("host") ?? "";
    return host === "shop.accounts.localhost"
      ? Response.json({ ...shopOf("same.localhost"), hostname: host, kind: "account" })
      : Response.json(shopOf(host));
  }
  if (url.pathname === "/internal/v1/previews/resolve")
    return Response.json({
      site: shopOf("iso.localhost"),
      revision_number: 7,
      expires_at: new Date(NOW + 3_600_000).toISOString(),
    });
  if (state.closed && req.method === "POST" && url.pathname === "/storefront/v1/cart")
    return Response.json({ code: "shop_closed" }, { status: 409 });
  return api.fn(req);
};

const JSON_BODY = { "content-type": "application/json" };
const send = (
  url: string,
  method = "GET",
  headers: Record<string, string> = {},
  body?: string,
): Promise<Response> => {
  const { host, origin } = new URL(url);
  return gw.fetch(
    new Request(url, {
      method,
      headers: { host, origin, "sec-fetch-site": "same-origin", ...headers },
      ...(method === "GET" || method === "HEAD" ? {} : { body: body ?? "{}" }),
    }),
  );
};
const NAVIGATION = {
  accept: "text/html",
  "sec-fetch-mode": "navigate",
  "sec-fetch-dest": "document",
};

beforeAll(async () => {
  const root = await mkdtemp(path.join(tmpdir(), "shop312-"));
  theme = (await buildArtifact(root, "theme", themeWorker, { "_astro/app.js": "1" })).id;
  checkout = (
    await buildArtifact(root, "checkout", checkoutWorker, {
      "_checkout/0123456789abcdef/app.js": "1",
    })
  ).id;
  gw = createGateway({
    artifactRoot: root,
    resolver: new ApiResolver("http://api.test", "edge-token", upstream),
    previews: new ApiPreviewResolver("http://api.test", "edge-token", upstream),
    apiOrigin: "http://api.test",
    mediaOrigin: "http://media.test",
    scheme: "http",
    purgeToken: "purge-token-0123456789abcdef",
    pageTokenSecret: "test-page-token-secret-0123456789abcdef",
    upstream,
    log: () => {},
  });
});

beforeEach(async () => {
  await gw.admin(
    new Request("http://edge.test/_edge/purge", {
      method: "POST",
      headers: { authorization: "Bearer purge-token-0123456789abcdef" },
      body: '{"all":true}',
    }),
  );
  vi.useFakeTimers({ toFake: ["Date"], now: NOW });
  resolves = 0;
  state = { closes_at: new Date(NOW - 1000).toISOString(), closed };
});
afterEach(() => vi.useRealTimers());
afterAll(async () => {
  await gw?.dispose();
});

const SHOPPING = [
  "/",
  "/en",
  "/en/c/trika",
  "/c/trika",
  "/p/tricko",
  "/search?q=tri",
  "/blog",
  "/pages/o-nas",
  "/llms.txt",
  "/sitemap.xml",
  "/sitemap-1.xml",
  "/feeds/heureka.xml",
  "/unknown/new/page",
];
const CALLS: [string, string][] = [
  ["GET", "/_p/cart"],
  ["POST", "/_p/cart/lines"],
  ["GET", "/_p/public/shop"],
  ["GET", "/en/_p/public/shop"],
  ["GET", "/_p/recommendations"],
  ["POST", "/_p/mcp"],
  ["POST", "/en/_p/mcp"],
  ["POST", "/_p/watch"],
  ["POST", "/en/_p/watch"],
  ["POST", "/_p/newsletter"],
  ["POST", "/_p/checkout/start"],
  ["GET", "/_p/checkout"],
  ["PUT", "/_p/checkout/contact"],
  ["POST", "/_p/order-again"],
];
const CHECKOUT_PAGES = [
  "/checkout",
  "/checkout/identify",
  "/checkout/placement",
  `/restore-cart?token=${TOKEN}`,
  `/_p/order-again?token=${TOKEN}`,
];
const ISOLATED_CHECKOUT = [
  "/",
  `/start?h=${TOKEN}`,
  `/restore-cart?token=${TOKEN}`,
  `/_p/order-again?token=${TOKEN}`,
];

describe("a closed shop", () => {
  const shops = ["http://same.localhost:8280", "http://iso.localhost:8280"];
  test.each([
    ...shops.flatMap((origin) => SHOPPING.map((p) => `${origin}${p}`)),
    ...CHECKOUT_PAGES.map((p) => `${shops[0]}${p}`),
    ...ISOLATED_CHECKOUT.map((p) => `http://checkout.iso.localhost:8280${p}`),
  ])("answers %s with the closed page", async (url) => {
    api.calls.length = 0;
    const res = await send(url, "GET", NAVIGATION);
    expect(res.status).toBe(503);
    expect(res.headers.get("retry-after")).toBe("3600");
    expect(res.headers.get("cache-control")).toBe("no-store");
    expect(res.headers.get("x-robots-tag")).toBe("noindex");
    expect(res.headers.get("referrer-policy"), "the address can carry a token").toBe("no-referrer");
    const html = await res.text();
    expect(html).toMatch(/<h1>(Obchod je zavřený|This shop is closed)<\/h1>/);
    expect(html).not.toContain("theme ");
    expect(api.calls, "no cart, link or page is asked for").toEqual([]);
  });

  test.each([
    ...shops.flatMap((origin) => CALLS.map(([m, p]) => [m, `${origin}${p}`])),
    ["PUT", "http://checkout.iso.localhost:8280/_p/checkout/contact"],
    ["POST", "http://checkout.iso.localhost:8280/_p/flows/restore-cart"],
  ])("refuses %s %s", async (method, url) => {
    api.calls.length = 0;
    const res = await send(url ?? "", method);
    expect(res.status).toBe(503);
    expect(await res.json()).toMatchObject({ code: "shop_closed", status: 503 });
    expect(api.calls).toEqual([]);
  });

  test.each([
    ...["http://same.localhost:8280", "http://checkout.iso.localhost:8280"].flatMap((origin) =>
      [
        "/payment-return",
        "/withdraw",
        "/consent",
        "/review",
        "/newsletter",
        "/newsletter/confirm",
        "/watch/unsubscribe",
        "/flows/unsubscribe",
        "/_checkout/0123456789abcdef/app.js",
        "/_p/tokens.css",
        "/media/t-demo/x.webp",
        "/account",
      ].map((p) => `${origin}${p}`),
    ),
    `http://same.localhost:8280/o/${ORDER_LINK}`,
    `http://same.localhost:8280/o/${ORDER}`,
    `http://same.localhost:8280/_p/orders/${ORDER}/payment`,
    `http://checkout.iso.localhost:8280/o/${TOKEN}`,
    `http://checkout.iso.localhost:8280/_p/orders/${TOKEN}/payment`,
    `http://checkout.iso.localhost:8280/_p/fake-pay/${ORDER}`,
    "http://same.localhost:8280/robots.txt",
    "http://same.localhost:8280/_astro/app.js",
    "http://same.localhost:8280/pages/obchodni-podminky",
    "http://same.localhost:8280/en/pages/terms",
    "http://shop.accounts.localhost:8280/account",
    "http://shop.accounts.localhost:8280/_p/account/me",
  ])("still serves %s as before", async (url) => {
    const now = await send(url, "GET", NAVIGATION);
    state = { closes_at: null, closed: null };
    const open = await send(url, "GET", NAVIGATION);
    expect(now.status).not.toBe(503);
    expect([now.status, now.headers.get("location")]).toEqual([
      open.status,
      open.headers.get("location"),
    ]);
    expect(await now.text()).toBe(await open.text());
  });

  test("says who the seller is, in the visitor's language, and nothing about money", async () => {
    const cs = await (await send("http://same.localhost:8280/", "GET", NAVIGATION)).text();
    expect(cs).toContain('<html lang="cs">');
    expect(cs).toContain("Kočka &#38; &#60;b&#62;Pes&#60;/b&#62;");
    expect(cs).toContain("IČO: 12345678");
    expect(cs).toContain('href="mailto:obchod@example.test"');
    expect(cs).toContain('href="http://same.localhost:8280/pages/obchodni-podminky"');
    expect(cs).toContain('href="http://shop.accounts.localhost:8280/account"');
    const en = await (await send("http://same.localhost:8280/en/c/x", "GET", NAVIGATION)).text();
    expect(en).toContain('<html lang="en">');
    for (const slug of ["terms", "soukromi", "widerruf"])
      expect(en).toContain(`href="http://same.localhost:8280/en/pages/${slug}"`);
    expect(en).not.toContain("obchodni-podminky");
    expect(cs).toContain('href="http://same.localhost:8280/pages/widerruf"');
    expect([cs.includes("Česko"), en.includes("Czechia")]).toEqual([true, true]);
    for (const html of [cs, en])
      expect(html).not.toMatch(/platb|předplat|tarif|nezaplat|subscri|unpaid|billing|trial/i);
  });

  test("lets an order through: commerce knows whether it was already made", async () => {
    api.calls.length = 0;
    const url = "http://checkout.iso.localhost:8280/_p/checkout/place-order";
    const headers = { ...JSON_BODY, "idempotency-key": "k-1" };
    expect((await send(url, "POST", headers)).status).toBe(201);
    expect(api.calls.map((c) => c.headers["idempotency-key"])).toEqual(["k-1"]);
  });

  test("works without company details and for HEAD", async () => {
    const nobody = Object.fromEntries(Object.keys(closed.seller).map((k) => [k, ""]));
    const seller = nobody as typeof closed.seller;
    state = { ...state, closed: { ...closed, seller, legal_pages: [] } };
    const res = await send("http://same.localhost:8280/", "GET", NAVIGATION);
    expect(await res.text()).not.toContain("Prodejce");
    const head = await send("http://same.localhost:8280/", "HEAD", NAVIGATION);
    expect([head.status, await head.text()]).toEqual([503, ""]);
  });

  test("is shown to its staff through the preview, without a cart", async () => {
    const preview = "http://preview-7--iso.localhost:8280";
    const cookie = `__Host-preview=${PREVIEW_TOKEN}`;
    const res = await send(`${preview}/c/trika`, "GET", { ...NAVIGATION, cookie });
    expect(res.status).toBe(200);
    expect(await res.text()).toContain("theme /c/trika");
    const add = await send(
      `${preview}/_p/cart/lines`,
      "POST",
      { cookie, ...JSON_BODY },
      '{"variant_id":"v"}',
    );
    expect([add.status, await add.json()]).toEqual([409, { code: "shop_closed" }]);
  });
});

describe("the moment of closing and of paying", () => {
  const HOME = "http://same.localhost:8280/";

  test("a kept answer ends at the minute the shop closes", async () => {
    const closesAt = NOW + 30_000;
    state = { closes_at: new Date(closesAt).toISOString(), closed: null };
    expect((await send(HOME)).status).toBe(200);
    vi.setSystemTime(closesAt - 1);
    expect((await send(HOME)).status).toBe(200);
    expect(resolves, "kept until then").toBe(1);

    state = { ...state, closed };
    vi.setSystemTime(closesAt);
    expect((await send(HOME)).status).toBe(503);
  });

  test("paying opens the shop with the next request, without a purge", async () => {
    vi.setSystemTime(NOW + 3_600_000);
    expect((await send(HOME)).status).toBe(503);
    state = { closes_at: null, closed: null };
    const res = await send(HOME);
    expect(res.status).toBe(200);
    expect(await res.text()).toContain("theme /");
  });
});
