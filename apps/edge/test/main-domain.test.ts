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
const MAIN = "http://www.lnen.example:8280";
const NAVIGATE = {
  "sec-fetch-site": "none",
  "sec-fetch-mode": "navigate",
  "sec-fetch-dest": "document",
};

let gw: Gateway;
const api = fakeApi();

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
    redirect_hostname: hostname === "www.lnen.example" ? null : "www.lnen.example",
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
    resolver: new ApiResolver("http://api.test", "edge-token", async (req) =>
      Response.json(resolved(new URL(req.url).searchParams.get("host") ?? "")),
    ),
    checkoutArtifact: checkout.id,
    apiOrigin: "http://api.test",
    mediaOrigin: "http://media.test",
    scheme: "http",
    purgeToken: "purge-token-0123456789abcdef",
    pageTokenSecret: "test-page-token-secret-0123456789abcdef",
    upstream: api.fn,
    log: () => {},
    previews: {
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
