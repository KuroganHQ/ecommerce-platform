import { readFile } from "node:fs/promises";
import { Hono } from "hono";
import { adRoutes } from "./ads.ts";
import { balikovnaRoutes } from "./balikovna.ts";
import { balikovnaPointRoutes } from "./balikovna-points.ts";
import { besteronRoutes } from "./besteron.ts";
import { cnbRoutes } from "./cnb.ts";
import { dpdCzRoutes } from "./dpd-cz.ts";
import { dpdCzPointRoutes } from "./dpd-cz-points.ts";
import { ecbRoutes } from "./ecb.ts";
import { ecomailRoutes } from "./ecomail.ts";
import { fioRoutes } from "./fio.ts";
import { githubRoutes } from "./github.ts";
import { glsRoutes } from "./gls.ts";
import { glsPointRoutes } from "./gls-points.ts";
import { googleRoutes } from "./google.ts";
import { gopayRoutes } from "./gopay.ts";
import { heurekaRoutes } from "./heureka.ts";
import { inpostRoutes } from "./inpost.ts";
import { inpostPointRoutes } from "./inpost-points.ts";
import { packetaRoutes } from "./packeta.ts";
import { packetaApiRoutes } from "./packeta-api.ts";
import { paypalRoutes } from "./paypal.ts";
import { payuRoutes } from "./payu.ts";
import { pplRoutes } from "./ppl.ts";
import { searchConsoleRoutes } from "./search-console.ts";
import { shopifyRoutes } from "./shopify.ts";
import { stripeBillingRoutes } from "./stripe-billing.ts";
import { tatrapayRoutes } from "./tatrapay.ts";
import { viesRoutes } from "./vies.ts";
import { webhookRoutes } from "./webhooks.ts";
import { woocommerceRoutes } from "./woocommerce.ts";

/**
 * Local stand-ins for third-party APIs (Packeta, PPL, GLS, InPost, DPD, Balíkovna, PayU, Tatra banka, PayPal, Besteron, GoPay, Stripe for the plans, Google sign-in, Google Search Console, GitHub, Shopify, Ecomail, WooCommerce, ČNB, bank, ad platforms, DNS).
 * The real mock endpoints arrive with the work packages that call them.
 */
export const app = new Hono();

app.get("/healthz", (c) => c.json({ status: "ok" }));

packetaRoutes(app);
packetaApiRoutes(app);
pplRoutes(app);
glsRoutes(app);
payuRoutes(app);
besteronRoutes(app);
inpostRoutes(app);
dpdCzRoutes(app);
dpdCzPointRoutes(app);
balikovnaRoutes(app);
balikovnaPointRoutes(app);
inpostPointRoutes(app);
glsPointRoutes(app);
tatrapayRoutes(app);
paypalRoutes(app);
gopayRoutes(app);
searchConsoleRoutes(app);
googleRoutes(app);
githubRoutes(app);
cnbRoutes(app);
ecbRoutes(app);
ecomailRoutes(app);
fioRoutes(app);
viesRoutes(app);
shopifyRoutes(app);
webhookRoutes(app);
adRoutes(app);
heurekaRoutes(app);
stripeBillingRoutes(app);
woocommerceRoutes(app);

const DNS_TYPE_CODES = { A: 1, CNAME: 5, TXT: 16, AAAA: 28 } as const;
type RecordType = keyof typeof DNS_TYPE_CODES;
const records = new Map<string, string[]>();
const certificates = new Set<string>();
const MAX_NAMES = 10_000;

function dnsName(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const name = raw.trim().toLowerCase().replace(/\.$/, "");
  return name.length > 0 && name.length <= 253 && /^[a-z0-9_.-]+$/.test(name) ? name : null;
}

const recordsOf = (name: string, type: RecordType) => records.get(`${type} ${name}`) ?? [];

app.get("/dns/query", (c) => {
  const name = dnsName(c.req.query("name"));
  const type = (Object.keys(DNS_TYPE_CODES) as RecordType[]).find(
    (t) => t === c.req.query("type") || String(DNS_TYPE_CODES[t]) === c.req.query("type"),
  );
  if (!name || !type) return c.json({ error: "invalid name or type" }, 400);
  const answer: { name: string; type: number; TTL: number; data: string }[] = [];
  let at = name;
  for (let hop = 0; type !== "CNAME" && hop < 8; hop++) {
    const alias = recordsOf(at, "CNAME")[0];
    if (!alias) break;
    answer.push({ name: at, type: DNS_TYPE_CODES.CNAME, TTL: 60, data: `${alias}.` });
    at = alias;
  }
  for (const value of recordsOf(at, type))
    answer.push({
      name: at,
      type: DNS_TYPE_CODES[type],
      TTL: 60,
      data: type === "TXT" ? JSON.stringify(value) : value,
    });
  return c.json({ Status: 0, ...(answer.length ? { Answer: answer } : {}) });
});

app.put("/dns/records", async (c) => {
  const body = (await c.req.json().catch(() => null)) as {
    name?: unknown;
    type?: unknown;
    records?: unknown;
  } | null;
  const name = dnsName(body?.name);
  const type = body?.type;
  const values = body?.records;
  const valid =
    Array.isArray(values) &&
    values.length <= 20 &&
    values.every((r) => typeof r === "string" && r.length <= 255);
  if (!name || typeof type !== "string" || !Object.hasOwn(DNS_TYPE_CODES, type) || !valid)
    return c.json({ error: "expected { name, type, records: string[] }" }, 400);
  const key = `${type} ${name}`;
  if (!records.has(key) && records.size >= MAX_NAMES) return c.json({ error: "zone full" }, 507);
  records.set(key, values as string[]);
  return c.json({ name, type, records: values });
});

app.get("/certificates", (c) =>
  certificates.has(dnsName(c.req.query("host")) ?? "") ? c.text("valid") : c.text("none", 404),
);

app.put("/certificates", async (c) => {
  const body = (await c.req.json().catch(() => null)) as { host?: unknown; valid?: unknown } | null;
  const host = dnsName(body?.host);
  if (!host || typeof body?.valid !== "boolean")
    return c.json({ error: "expected { host, valid: boolean }" }, 400);
  if (body.valid && certificates.size < MAX_NAMES) certificates.add(host);
  else certificates.delete(host);
  return c.json({ host, valid: certificates.has(host) });
});

/**
 * Demo merchant feed host (WP13a): the old shop's Heureka/Google feeds and product photos, so a
 * URL import runs end to end locally. The worker's SSRF-safe client reaches this host only via
 * the dev allowlist (`SAFE_FETCH_ALLOW_HOSTS=mocks`, A21). Fixed file names only.
 */
const FIXTURES = new URL("../../../fixtures/", import.meta.url);
const FEEDS = new Set(["heureka-demo.xml", "google-demo.xml"]);

app.get("/feeds/:name", async (c) => {
  const name = c.req.param("name");
  if (!FEEDS.has(name)) return c.text("Not found", 404);
  const body = await readFile(new URL(`feeds/${name}`, FIXTURES));
  return c.body(body, 200, { "content-type": "application/xml; charset=utf-8" });
});

app.get("/images/demo/:name", async (c) => {
  const name = c.req.param("name");
  if (!/^[a-z0-9-]{1,64}\.jpg$/.test(name)) return c.text("Not found", 404);
  try {
    const body = await readFile(new URL(`images/demo/${name}`, FIXTURES));
    return c.body(body, 200, { "content-type": "image/jpeg" });
  } catch {
    return c.text("Not found", 404);
  }
});

const STORE_SITEMAPS = new Set(["sitemap.xml", "sitemap-products.xml", "sitemap-pages.xml"]);
const STORE_PAGES = new Set([
  "tricko-basic",
  "mikina-crew",
  "taska-platena",
  "rozbity-zaznam",
  "ostry-popis",
  "o-nas",
]);

async function storeFile(name: string, type: string) {
  const body = await readFile(new URL(`store/${name}`, FIXTURES));
  return new Response(body, { headers: { "content-type": `${type}; charset=utf-8` } });
}

app.get("/", () => storeFile("index.html", "text/html"));

app.get("/:name{sitemap[a-z-]*\\.xml}", (c) => {
  const name = c.req.param("name");
  return STORE_SITEMAPS.has(name) ? storeFile(name, "application/xml") : c.text("Not found", 404);
});

app.get("/:page/", (c) => {
  const page = c.req.param("page");
  return STORE_PAGES.has(page) ? storeFile(`${page}.html`, "text/html") : c.text("Not found", 404);
});
