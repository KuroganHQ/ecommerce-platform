import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterAll, beforeAll, expect, test } from "vitest";
import { createGateway, type Gateway } from "../src/gateway.ts";
import { ApiResolver } from "../src/sites.ts";
import { buildArtifact, fakeApi, hostileTheme, platformCheckoutWorker, site } from "./fixtures.ts";

const OLD = "http://old.localhost:8280";
const SAME_ORIGIN = "http://fresh.localhost:8280";
const PREVIEW = "http://preview-1--old.localhost:8280";
const TOKEN = `${"a".repeat(32)}.1900000000.${"b".repeat(64)}`;
const PURGE_TOKEN = "purge-token-0123456789abcdef";
const MAIN = "http://www.lnen.example:8280";
const NAVIGATE = {
  "sec-fetch-site": "none",
  "sec-fetch-mode": "navigate",
  "sec-fetch-dest": "document",
};

let gw: Gateway;
const api = fakeApi();
const leadsTo: Record<string, string | null | "gone"> = {};

const get = (url: string, headers: Record<string, string> = {}, init: RequestInit = {}) =>
  gw.fetch(new Request(url, { ...init, headers: { host: new URL(url).host, ...headers } }));
const location = async (...args: Parameters<typeof get>) =>
  (await get(...args)).headers.get("location");

beforeAll(async () => {
  const root = await mkdtemp(path.join(tmpdir(), "shop180-main-"));
  const theme = await buildArtifact(root, "theme", hostileTheme("main"), {
    "_astro/app.main.js": "1",
  });
  const checkout = await buildArtifact(root, "checkout", platformCheckoutWorker, {
    "_checkout/0123456789abcdef/app.js": "1",
  });
  const resolved = (hostname: string) => ({
    hostname,
    shop_hostname: hostname,
    redirect_hostname:
      hostname in leadsTo
        ? leadsTo[hostname]
        : hostname === "www.lnen.example"
          ? null
          : "www.lnen.example",
    tenant_id: "t-demo",
    market_id: "m-cz",
    default_locale: "cs",
    locales: ["cs", "en"],
    storefront_token: "sf_demo_public",
    theme_artifact: theme.id,
    retained_artifacts: [],
    checkout_artifact: checkout.id,
    checkout_origins:
      hostname === "fresh.localhost"
        ? [
            {
              origin: SAME_ORIGIN,
              mode: "same_origin",
              mode_generation: 1,
              checkout_origin: SAME_ORIGIN,
            },
          ]
        : [],
  });
  gw = createGateway({
    artifactRoot: root,
    resolver: new ApiResolver("http://api.test", "edge-token", async (req) => {
      const host = new URL(req.url).searchParams.get("host") ?? "";
      return leadsTo[host] === "gone"
        ? Response.json({ code: "not_found" }, { status: 404 })
        : Response.json(resolved(host));
    }),
    checkoutArtifact: checkout.id,
    apiOrigin: "http://api.test",
    mediaOrigin: "http://media.test",
    scheme: "http",
    purgeToken: PURGE_TOKEN,
    pageTokenSecret: "test-page-token-secret-0123456789abcdef",
    upstream: api.fn,
    log: () => {},
    previews: {
      purge: () => {},
      resolve: async () => ({
        ...site({ theme_artifact: theme.id, redirect_host: "www.lnen.example" }),
        preview: { revision: 1, expiresAt: Date.now() + 60_000 },
      }),
    },
  });
});

afterAll(async () => {
  await gw?.dispose();
});

test("page reads on another domain of the market move to its main domain", async () => {
  const res = await get(`${OLD}/en/p/mug?size=1`);
  expect([res.status, res.headers.get("location")]).toEqual([301, `${MAIN}/en/p/mug?size=1`]);
  for (const path of ["/", "/feeds/cz/heureka.xml", "/sitemap.xml", "/robots.txt"])
    expect(await location(`${OLD}${path}`), path).toBe(`${MAIN}${path}`);
  expect(await location(`${OLD}/`, {}, { method: "HEAD" })).toBe(`${MAIN}/`);
  expect((await get(`${MAIN}/`)).status).toBe(200);
});

test("a checkout under way stays where it started", async () => {
  const checkout = await get("http://checkout.old.localhost:8280/checkout");
  expect(checkout.headers.get("location") ?? "").not.toContain("lnen.example");
  const same = await get(`${SAME_ORIGIN}/checkout`, {
    ...NAVIGATE,
    cookie: "__Host-Http-cart=sameorigintoken_00000000000000000042",
  });
  expect([same.status, same.headers.get("location")]).toEqual([200, null]);
});

test("writes, platform calls and previews are answered on the domain asked", async () => {
  expect(await location(`${OLD}/p/mug`, {}, { method: "POST" })).toBeNull();
  expect((await get(`${OLD}/_p/cart`)).status).toBe(200);
  const preview = await get(`${PREVIEW}/`, { cookie: `__Host-preview=${TOKEN}` });
  expect([preview.status, preview.headers.get("location")]).toEqual([200, null]);
});

test("platform calls under a language prefix stay too, pages keep their prefix", async () => {
  expect(await location(`${OLD}/en/_p/public/search/suggest?q=mug`)).toBeNull();
  expect(await location(`${OLD}/en/_p/watch`)).toBeNull();
  expect(await location(`${OLD}/en/p/mug`)).toBe(`${MAIN}/en/p/mug`);
});

const purge = () =>
  gw.admin(
    new Request("http://edge/_edge/purge", {
      method: "POST",
      headers: { authorization: `Bearer ${PURGE_TOKEN}` },
      body: JSON.stringify({ tenant_id: "t-demo" }),
    }),
  );
const remember = (shop: string) => get(`${shop}/_p/cart`);

test("two domains never lead to each other while the edge remembers an old answer", async () => {
  const [a, b] = ["http://a.localhost:8280", "http://b.localhost:8280"];
  leadsTo["a.localhost"] = null;
  leadsTo["b.localhost"] = "a.localhost";
  await remember(b);

  leadsTo["a.localhost"] = "b.localhost";
  leadsTo["b.localhost"] = null;
  expect((await get(`${a}/`)).status).toBe(200);
  expect((await get(`${b}/`)).status).toBe(200);

  await purge();
  expect(await location(`${a}/`)).toBe(`${b}/`);
  expect((await get(`${b}/`)).status).toBe(200);
});

test("an address remembered as leading to a removed domain opens the shop itself", async () => {
  const kept = "http://kept.localhost:8280";
  leadsTo["kept.localhost"] = "removed.localhost";
  leadsTo["removed.localhost"] = null;
  await remember(kept);

  leadsTo["kept.localhost"] = null;
  leadsTo["removed.localhost"] = "gone";
  expect((await get(`${kept}/`)).status).toBe(200);
});

test("checkout serves the shop's media on its own domain and is not redirected", async () => {
  for (const checkout of [
    "http://checkout.old.localhost:8280",
    MAIN.replace("www", "checkout.www"),
  ]) {
    const own = await get(`${checkout}/media/t-demo/a/x.avif`);
    expect(own.headers.get("location"), checkout).toBeNull();
    expect(api.calls.at(-1)?.url).toBe("http://media.test/media/t-demo/a/x.avif");
    const calls = api.calls.length;
    expect((await get(`${checkout}/media/t-other/a/x.avif`)).status, checkout).toBe(404);
    expect(api.calls.length).toBe(calls);
  }
});
