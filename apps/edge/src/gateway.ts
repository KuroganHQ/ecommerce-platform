import { createHash, createHmac, randomUUID, timingSafeEqual } from "node:crypto";
import { readdir, rename, rm, stat } from "node:fs/promises";
import path from "node:path";
import {
  type ArtifactManifest,
  isPlatformPath,
  PLATFORM_SEGMENTS,
  platformSegment,
  readManifest,
  tokensToCss,
  validateTokens,
} from "@platform/theme-kit";
import type { ArtifactFetcher } from "./artifacts.ts";
import {
  ARM_HEADER,
  assetsBinding,
  CHECKOUT_OPERATIONS,
  ContextRegistry,
  CTX_HEADER,
  contentType,
  readAsset,
  restrictedBinding,
  STOREFRONT_OPERATIONS,
  type Upstream,
} from "./bindings.ts";
import { HtmlCache, normalizeUrl, requestVerdict, responseVerdict } from "./cache.ts";
import {
  CHECKOUT_FORMS,
  type CheckoutForm,
  PLACE_ORDER_FORM,
  placeOrderBody,
} from "./checkout-forms.ts";
import { closedResponse, staysOpen } from "./closed-shop.ts";
import { type Counters, templateOf } from "./counters.ts";
import type { Assignment, Enroller } from "./experiments.ts";
import {
  contentSecurityPolicy,
  PLATFORM_REFERRER_POLICY,
  platformPageHeaders,
  securityHeaders,
  stripUntrusted,
  workerRequestHeaders,
  workerResponseHeaders,
} from "./headers.ts";
import {
  accountOrigin,
  CLEAR_IDT_COOKIE,
  callbackParameters,
  IDENTIFY_CALLBACK,
  IDENTIFY_FAILED,
  IDENTIFY_START,
  IDT_COOKIE,
  identifyUrl,
  idtCookie,
  isIdentifyValue,
  PLACEMENT_CALLBACK,
  PLACEMENT_FAILED,
  placementUrl,
} from "./identify.ts";
import {
  cleanUrl,
  failedLink,
  GRANT_FORMS,
  GRANT_PAGES,
  type GrantForm,
  grantCookie,
  isOrderPage,
  LINK_GRANT_COOKIE,
  LINK_GRANT_HEADER,
  type Link,
  linkIngress,
  NEWSLETTER_CLICK,
  ONE_CLICK_PREFIX,
  ORDER_AGAIN_PAGE,
  REOPEN_LINK_PAGE,
  REOPEN_LINK_PATH,
  RESTORE_PAGE,
  REVIEW_PAGE,
  WITHDRAWAL_PAGE,
} from "./link-exchange.ts";
import { LOOK_PREVIEW_PATH, LOOK_PREVIEW_TAG, lookPreviewScript } from "./look-preview.ts";
import { mainDomainRedirect } from "./main-domain.ts";
import {
  CLIENT_PAGE_TOKEN_HEADER,
  pageToken,
  verifyPageToken,
  WORKER_GRANT_PAGE_TOKEN_HEADER,
  WORKER_PAGE_TOKEN_HEADER,
} from "./page-token.ts";
import {
  admitNavigation,
  isPlatformPagePath,
  isSameOriginCheckoutPath,
  STALE_CHECKOUT_PAGE,
  UNSUPPORTED_BROWSER_PAGE,
} from "./platform-pages.ts";
import { type NodeBinding, WorkerPool } from "./runtime.ts";
import {
  CachedResolver,
  classifyHost,
  normalizeHost,
  PREVIEW_HOST_RE,
  PREVIEW_TOKEN_RE,
  type PreviewResolver,
  type SameOriginSite,
  type Site,
  type SiteResolver,
  sameOriginShop,
  splitLocale,
} from "./sites.ts";

export interface GatewayOptions {
  artifactRoot: string;
  resolver: SiteResolver;
  /**
   * The platform-owned checkout artifact (same bundle for all tenants, spec §9.4) when the
   * resolved site does not name one (tests, local fallbacks).
   */
  checkoutArtifact?: string;
  /** Downloads artifacts missing under `artifactRoot` from the API (A22); absent = local only. */
  artifacts?: ArtifactFetcher;
  /** Storefront API origin, e.g. `http://api:8000`. */
  apiOrigin: string;
  /** Public media origin (image variants), proxied under `/media/*`. */
  mediaOrigin: string;
  /** Public scheme of storefront URLs. Never taken from client headers. */
  scheme?: "http" | "https";
  /** Bearer token for `/_edge/purge` (distinct service token, spec A7). */
  purgeToken: string;
  /**
   * The pickup-point widget library (`PACKETA_WIDGET_URL`); its origin is allowed as a script
   * and frame source on the checkout origin only. Default: Packeta's.
   */
  packetaWidgetUrl?: string;
  upstream?: Upstream;
  /** Cookieless page/search counters (A20); flushed to the API by the server. */
  counters?: Counters;
  renderTimeoutMs?: number;
  log?: (event: Record<string, unknown>) => void;
  /** Theme previews (`preview-<n>--<shop>`, WP23): token verification through the API. */
  previews?: PreviewResolver;
  /** The admin origin, the only one allowed to frame previews (A21). */
  adminOrigin?: string;
  /** Signed rate identities for local Playwright contexts; never configured in production. */
  e2eRateSecret?: string;
  experiments?: Enroller;
  pageTokenSecret?: string;
}

const SPECULATION_RULES = JSON.stringify({
  prerender: [
    {
      where: {
        and: [
          { href_matches: "/*" },
          {
            not: {
              href_matches: [
                ...PLATFORM_SEGMENTS.flatMap((s) => [
                  `/${s}{/*}?`,
                  `/:locale([a-zA-Z]{2}(?:-[a-zA-Z]{2})?)/${s}{/*}?`,
                ]),
                "/*%*",
                "//*",
                "/*//*",
              ],
            },
          },
          { not: { selector_matches: "[rel~=nofollow], [data-no-prerender]" } },
        ],
      },
      eagerness: "moderate",
    },
  ],
});

const CART_OPS: { method: string; path: RegExp }[] = [
  { method: "GET", path: /^$/ },
  { method: "POST", path: /^\/lines$/ },
  { method: "PATCH", path: /^\/lines\/[A-Za-z0-9_-]{1,64}$/ },
  { method: "DELETE", path: /^\/lines\/[A-Za-z0-9_-]{1,64}$/ },
  { method: "POST", path: /^\/coupons$/ },
  { method: "DELETE", path: /^\/coupons\/[A-Za-z0-9_-]{1,64}$/ },
];

const ACCOUNT_OPS: { method: string; path: RegExp }[] = [
  { method: "GET", path: /^\/consent$/ },
  { method: "POST", path: /^\/consent$/ },
  { method: "POST", path: /^\/orders\/[0-9a-f-]{36}\/withdrawal$/ },
  { method: "POST", path: /^\/orders\/[0-9a-f-]{36}\/order-again$/ },
  { method: "POST", path: /^\/magic-link$/ },
  { method: "POST", path: /^\/magic-link\/consume$/ },
  { method: "POST", path: /^\/google\/start$/ },
  { method: "DELETE", path: /^\/google$/ },
  { method: "POST", path: /^\/login$/ },
  { method: "POST", path: /^\/logout$/ },
  { method: "GET", path: /^\/me$/ },
  { method: "POST", path: /^\/password$/ },
  { method: "GET", path: /^\/addresses$/ },
  { method: "POST", path: /^\/addresses$/ },
  { method: "PUT", path: /^\/addresses\/[0-9a-f-]{36}$/ },
  { method: "DELETE", path: /^\/addresses\/[0-9a-f-]{36}$/ },
];

/** Checkout operations on the checkout origin (`/_p/checkout/*`, WP10, spec §8.2). */
const CHECKOUT_OPS: { method: string; path: RegExp }[] = [
  { method: "GET", path: /^(\/pickup-points)?$/ },
  { method: "PUT", path: /^\/(contact|addresses|shipping|payment|coupon)$/ },
  { method: "POST", path: /^\/place-order$/ },
];

const SAME_ORIGIN_CHECKOUT_OPS: { method: string; path: RegExp }[] = [
  { method: "GET", path: /^(\/pickup-points)?$/ },
  { method: "PUT", path: /^\/(shipping|payment|coupon)$/ },
];

/** The order page's operations (`/_p/orders/<order token>/*`, A4, A10). */
const WITHDRAW_OPS: { method: string; path: RegExp }[] = [
  { method: "POST", path: /^$/ },
  { method: "POST", path: /^\/[0-9a-f]{64}$/ },
];

const ORDER_OPS: { method: string; path: RegExp }[] = [
  { method: "GET", path: /^\/[0-9a-f]{64}$/ },
  { method: "GET", path: /^\/[0-9a-f]{64}\/payment$/ },
  { method: "POST", path: /^\/[0-9a-f]{64}\/payment-attempts$/ },
  { method: "POST", path: /^\/[0-9a-f]{64}\/payment-attempts\/[0-9a-f-]{36}\/init$/ },
  // WP11: the Stripe test simulator (the API answers 404 unless it runs without a real key).
  { method: "POST", path: /^\/[0-9a-f]{64}\/payment-attempts\/[0-9a-f-]{36}\/simulate$/ },
];

const ORDER_ID = "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
const ATTEMPT = "[0-9a-f-]{36}";
const SAME_ORIGIN_WITHDRAW_OPS = new Map([
  ["", "/link-grants/withdrawal-request"],
  ["/declaration", "/link-grants/withdrawal"],
]);

const SAME_ORIGIN_ORDER_OPS: { method: string; path: RegExp }[] = [
  { method: "GET", path: new RegExp(`^/${ORDER_ID}$`) },
  { method: "GET", path: new RegExp(`^/${ORDER_ID}/payment$`) },
  { method: "POST", path: new RegExp(`^/${ORDER_ID}/payment-attempts$`) },
  { method: "POST", path: new RegExp(`^/${ORDER_ID}/payment-attempts/${ATTEMPT}/init$`) },
  { method: "POST", path: new RegExp(`^/${ORDER_ID}/payment-attempts/${ATTEMPT}/simulate$`) },
];

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const ACCOUNT_PAGE_RE =
  /^\/account(?:\/(?:addresses|security|verify|consent)|\/orders\/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})?$/;
/** Where the fake pay page may send the customer back to: the order page only. */
const ORDER_PAGE_RE = /^\/o\/[0-9a-f]{64}$/;
const LEGACY_CHECKOUT_PAGES = new Map([
  ["/", "/checkout"],
  ["/withdraw", "/withdraw"],
  ["/review", "/review"],
  ["/restore-cart", "/restore-cart"],
  ["/payment-return", "/payment-return"],
  ["/consent", "/consent"],
  ["/newsletter", "/newsletter"],
  ["/newsletter/confirm", "/newsletter/confirm"],
  ["/watch/confirm", "/watch/confirm"],
  ["/watch/unsubscribe", "/watch/unsubscribe"],
  ["/watch/unsubscribed", "/watch/unsubscribed"],
  ["/flows/unsubscribe", "/flows/unsubscribe"],
  ["/flows/unsubscribed", "/flows/unsubscribed"],
  ["/_p/newsletter/click", "/newsletter/click"],
  ["/_p/newsletter/unsubscribe", "/newsletter"],
  ["/_p/flows/unsubscribe", "/flows/unsubscribe"],
]);

const SECTION_ID = /^s-[a-z0-9]{1,62}$/;
const MAX_JSON_BODY = 16 * 1024;
/** A review form: 4000 characters of body, URL-encoded (up to 6 bytes per character). */
const MAX_REVIEW_FORM = 64 * 1024;
const MAX_EVENTS_BODY = 64 * 1024;
/** Context, limit and up to 12 recently viewed ids fit well under this. */
const MAX_RECOMMENDATIONS_QUERY = 1024;
const SHOP_CART_COOKIE = "cart";
const CHECKOUT_CART_COOKIE = "__Host-cart";
const SAME_ORIGIN_CART_COOKIE = "__Host-Http-cart";
const LANGUAGE_COOKIE = "__Host-Http-lang";
const LANGUAGE_PARAM = "lang";
/**
 * Binds a checkout handoff to the browser that started it (WP26). Scoped to the shop host so
 * `checkout.<shop_host>` receives it; a cross-site page cannot plant it, so a link carrying an
 * attacker's `h` finds no matching cookie. Sec-Fetch-Site cannot do this: Firefox sends
 * `cross-site` or nothing on the shop's own 303. The cookie holds SHA-256(h), never `h`, so
 * other hosts under the shop domain never receive the redeemable token, and is named per
 * handoff so concurrent tabs do not clobber each other. Residual: a same-site (descendant)
 * host can still toss a cookie, as it could forge Sec-Fetch-Site before; same-site hosts are
 * trusted (docs/follow-ups.md).
 */
const handoffDigest = (h: string) => createHash("sha256").update(h).digest("hex");
const handoffCookieName = (digest: string) => `__Secure-hf-${digest.slice(0, 16)}`;
const handoffCookie = (shopHost: string, digest: string, value: string, maxAge: number) =>
  `${handoffCookieName(digest)}=${value}; Domain=${shopHost}; Path=/start; HttpOnly; Secure; SameSite=Lax; Max-Age=${maxAge}`;
/** Customer session (A1): checkout origin only, host-only via the `__Host-` prefix. */
const SESSION_COOKIE = "__Host-sid";
const SESSION_MAX_AGE = 30 * 86_400;
const GOOGLE_COOKIE = "__Host-Http-google";
const GOOGLE_RETURN = "/google/return";
const CLEAR_SESSION_COOKIE = `${SESSION_COOKIE}=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0`;
/**
 * Consent (A20, `docs/decisions/consent-contract.md`): the anonymous subject id (HttpOnly) and a
 * script-readable summary, both for the shop host and its checkout subdomain, set only after a
 * choice. 13 months.
 */
const CONSENT_ID_COOKIE = "__Secure-consent_id";
const CONSENT_COOKIE = "consent";
const EXPERIMENTS_COOKIE = "__Secure-consent_exp";
const CONSENT_ID_MAX_AGE = 396 * 86_400;
/** Same lifetime and format as the SDK's own write (`@platform/storefront-sdk/consent`). */
const CONSENT_MAX_AGE = 180 * 86_400;
const CONSENT_ID_RE = /^[0-9a-f]{32}$/;
/** Granted purposes, comma-separated; empty = decided, nothing granted. */
const CONSENT_SUMMARY_RE = /^([a-z_]{1,32}(,[a-z_]{1,32}){0,9})?$/;
/** One address, as Caddy appends it to `X-Forwarded-For`. */
const IP_RE = /^[0-9A-Fa-f:.]{2,45}$/;
const E2E_RATE_ID = /^([0-9a-f]{24})\.([0-9a-f]{64})$/;

function signedRateIp(header: string | null, secret: string | undefined): string | undefined {
  if (!secret || !header) return undefined;
  const match = E2E_RATE_ID.exec(header);
  if (!match) return undefined;
  const [, id, mac] = match;
  if (!id || !mac) return undefined;
  const expected = createHmac("sha256", secret).update(id).digest();
  const supplied = Buffer.from(mac, "hex");
  if (supplied.length !== expected.length || !timingSafeEqual(supplied, expected)) return undefined;
  return `10.215.${expected[0]}.${expected[1]}`;
}

const text = (status: number, body: string, headers: Record<string, string> = {}) =>
  new Response(body, {
    status,
    headers: {
      "content-type": "text/plain; charset=utf-8",
      "cache-control": "no-store",
      ...headers,
    },
  });

const problem = (status: number, code: string, detail: string) =>
  Response.json(
    { type: "about:blank", title: code, status, code, detail },
    {
      status,
      headers: { "content-type": "application/problem+json", "cache-control": "no-store" },
    },
  );

function readCookie(headers: Headers, name: string): string | undefined {
  for (const part of (headers.get("cookie") ?? "").split(";")) {
    const i = part.indexOf("=");
    if (i > 0 && part.slice(0, i).trim() === name) return part.slice(i + 1).trim() || undefined;
  }
  return undefined;
}

const inLanguage = <S extends Site>(site: S, asked: string | null | undefined): S =>
  asked && site.locales.includes(asked) ? { ...site, locale: asked } : site;

const inCheckoutLanguage = <S extends Site>(site: S, req: Request, url: URL): S =>
  inLanguage(
    site,
    url.searchParams.get(LANGUAGE_PARAM) ?? readCookie(req.headers, LANGUAGE_COOKIE),
  );

function inLanguageOfPage<S extends Site>(site: S, req: Request, url: URL): S {
  const page = req.headers.get("referer");
  const read = page && URL.canParse(page) ? splitLocale(site, new URL(page).pathname) : null;
  return inLanguage(site, url.searchParams.get(LANGUAGE_PARAM) ?? read?.locale);
}

function rememberLanguage(site: Site, headers: Headers) {
  if (site.locales.length > 1)
    headers.append(
      "set-cookie",
      `${LANGUAGE_COOKIE}=${site.locale}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=86400`,
    );
}

function experimentSubject(headers: Headers): string | undefined {
  const subject = readCookie(headers, CONSENT_ID_COOKIE);
  if (!subject || !CONSENT_ID_RE.test(subject)) return undefined;
  if (readCookie(headers, EXPERIMENTS_COOKIE) !== "1") return undefined;
  let summary: string;
  try {
    summary = decodeURIComponent(readCookie(headers, CONSENT_COOKIE) ?? "");
  } catch {
    return undefined;
  }
  return CONSENT_SUMMARY_RE.test(summary) && summary.split(",").includes("analytics")
    ? subject
    : undefined;
}

const TOKEN_RE = /^[A-Za-z0-9_-]{16,128}$/;

/**
 * A shopper-typed price ("199", "199,90", "1 299.5") in minor units, or null when malformed.
 * Shop currencies (CZK, EUR) have two decimals; the API bounds the value.
 */
export function priceToMinor(input: string): number | null {
  const m = /^(\d{1,9})(?:[.,](\d{1,2}))?$/.exec(input.replace(/[\s\u00a0]/g, ""));
  if (!m?.[1]) return null;
  const minor = Number(m[1]) * 100 + Number((m[2] ?? "").padEnd(2, "0"));
  return minor > 0 ? minor : null;
}
/** Preview access (A21): the token from the admin's link, kept in a partitioned cookie. */
const PREVIEW_COOKIE = "__Host-preview";
const PREVIEW_NOTICE = `<!doctype html><html lang="en"><meta charset="utf-8"><meta name="robots" content="noindex">
<title>Checkout is disabled in preview</title>
<main><h1>Checkout is disabled in preview</h1>
<p>This is a preview of an unpublished theme revision. Carts are not handed over to the checkout.</p>
<p><a href="/">Back to the preview</a></p></main></html>`;
const IDEMPOTENCY_KEY_RE = /^[\x21-\x7e]{1,255}$/;
/** A path on the same shop: one leading slash, no `//` or `/\` host smuggling, no spaces. */
const SAME_SHOP_PATH = /^\/(?![/\\])[^\s\\]*$/;
const CLEAR_CART_COOKIE = `${SHOP_CART_COOKIE}=; Path=/_p; HttpOnly; Secure; SameSite=Lax; Max-Age=0`;
/** `GET /_p/cart` before the first write (the SDK's `EmptyCart`): no cart is created. */
const EMPTY_CART = {
  id: null,
  lines: [],
  item_count: 0,
  coupon: null,
  subtotal: null,
  discount: null,
  total: null,
  vat: [],
  vat_total: null,
  free_shipping_remaining: null,
};

export function createGateway(opts: GatewayOptions) {
  const scheme = opts.scheme ?? "https";
  // The widget script and its iframe come from here (checkout CSP only).
  const widgetOrigin = opts.packetaWidgetUrl ? new URL(opts.packetaWidgetUrl).origin : undefined;
  const upstream: Upstream = opts.upstream ?? ((r) => fetch(r));
  const log = opts.log ?? ((e) => console.log(JSON.stringify(e)));
  const resolver =
    opts.resolver instanceof CachedResolver ? opts.resolver : new CachedResolver(opts.resolver);
  const registry = new ContextRegistry();
  const cache = new HtmlCache();
  const manifests = new Map<string, Promise<ArtifactManifest>>();
  /** When each local artifact was last needed (artifact GC of the cache volume). */
  const used = new Map<string, number>();
  /** Artifacts being deleted: loads wait for the deletion, then download afresh. */
  const pruning = new Map<string, Promise<void>>();
  const inflight = new Map<string, { generation: number; page: Promise<RenderedPage> }>();
  let outboundDenied = 0;

  const manifest = (id: string) => {
    used.set(id, Date.now());
    let m = manifests.get(id);
    if (!m) {
      m = (async () => {
        await pruning.get(id);
        await opts.artifacts?.ensure(id);
        return readManifest(opts.artifactRoot, id, (count) =>
          log({ level: "warn", msg: "reserved theme files dropped", artifact: id, count }),
        );
      })();
      manifests.set(id, m);
      m.catch(() => manifests.delete(id));
    }
    return m;
  };

  const pool = new WorkerPool({
    artifactRoot: opts.artifactRoot,
    bindings: (m, scope): Record<string, NodeBinding> => {
      const common = { registry, artifactId: m.id, scope, apiOrigin: opts.apiOrigin, upstream };
      const assets = assetsBinding(opts.artifactRoot, m);
      return m.kind === "theme"
        ? {
            STOREFRONT: restrictedBinding({
              ...common,
              name: "STOREFRONT",
              operations: STOREFRONT_OPERATIONS,
            }),
            ASSETS: assets,
          }
        : {
            CHECKOUT: restrictedBinding({
              ...common,
              name: "CHECKOUT",
              operations: CHECKOUT_OPERATIONS,
            }),
            ASSETS: assets,
          };
    },
    onOutbound: (m, url) => {
      outboundDenied++;
      log({ level: "warn", msg: "outbound fetch denied", artifact: m.id, host: safeHost(url) });
    },
  });

  const apiHeaders = (site: Site, extra: Record<string, string> = {}) => ({
    "x-tenant": site.tenant_id,
    "x-market": site.market_id,
    "x-locale": site.locale,
    "x-storefront-token": site.storefront_token,
    ...(site.clientIp ? { "x-client-ip": site.clientIp } : {}),
    ...(site.shopOrigin ? { "x-shop-origin": site.shopOrigin } : {}),
    ...extra,
  });

  // --- static assets -------------------------------------------------------------------------

  /** `/_astro/*` from the active artifact, then retained ones (content-hashed names, A22). */
  async function serveAsset(
    ids: string[],
    path: string,
    immutable: boolean,
  ): Promise<Response | null> {
    for (const id of ids) {
      const m = await manifest(id).catch(() => null);
      const buf = m && (await readAsset(opts.artifactRoot, m, path));
      if (buf) {
        return new Response(buf, {
          headers: {
            "content-type": contentType(path),
            "cache-control": immutable
              ? "public, max-age=31536000, immutable"
              : "public, max-age=300",
            "x-content-type-options": "nosniff",
            // Assets are never documents: an .html/.svg opened directly runs sandboxed (opaque
            // origin, no script), so a theme cannot ship a page that bypasses the edge CSP.
            "content-security-policy": ASSET_CSP,
          },
        });
      }
    }
    return null;
  }

  async function checkoutAsset(site: Site, req: Request, p: string): Promise<Response> {
    if (req.method !== "GET" && req.method !== "HEAD")
      return text(405, "Method not allowed", { allow: "GET, HEAD" });
    const artifact = site.checkout_artifact ?? opts.checkoutArtifact;
    const asset = artifact ? await serveAsset([artifact], p, true) : null;
    return asset ?? text(404, "Not found");
  }

  const looks = new WeakMap<object, Look | null>();
  function lookOf(tokens: unknown, tenant: string): Look | null {
    if (typeof tokens !== "object" || tokens === null) return null;
    let look = looks.get(tokens);
    if (look === undefined) {
      try {
        look = styleOf(tokensToCss(validateTokens(tokens)));
      } catch (err) {
        look = null;
        log({ level: "error", msg: "saved look ignored", tenant, err: String(err) });
      }
      looks.set(tokens, look);
    }
    return look;
  }

  async function tokensCss(site: Site, req: Request): Promise<Response> {
    if (!site.theme_artifact) return text(404, "Not found");
    const m = await manifest(site.theme_artifact);
    const tested = site.experiment?.theme_arm?.look_test;
    const arm = tested ? themeArm(site, await enrolment(site, req.headers, "enrolled")) : undefined;
    const look = lookOf(arm ? arm.look : site.look, site.tenant_id);
    const css = look?.css ?? (m.tokens ? tokensToCss(m.tokens) : "");
    const etag = `"${sha256(css)}"`;
    const headers = { "cache-control": tested ? "private, no-cache" : "no-cache", etag };
    if (req.headers.get("if-none-match") === etag)
      return new Response(null, { status: 304, headers });
    return new Response(css, {
      headers: { ...headers, "content-type": "text/css; charset=utf-8" },
    });
  }

  // --- worker rendering ----------------------------------------------------------------------

  async function render(
    artifactId: string,
    url: URL,
    site: Site,
    extra: {
      cartToken?: string | undefined;
      sessionToken?: string | undefined;
      consentSubject?: string | undefined;
      scope?: string;
      experiment?: Assignment | undefined;
      pageToken?: string | undefined;
      grantPageToken?: string | undefined;
      linkGrant?: string | undefined;
      form?: URLSearchParams | undefined;
    } = {},
  ) {
    const ctxId = registry.open(site, artifactId, {
      cartToken: extra.cartToken,
      linkGrant: extra.linkGrant,
      sessionToken: extra.sessionToken,
      consentSubject: extra.consentSubject,
      experiment: extra.experiment,
    });
    try {
      const headers = workerRequestHeaders();
      headers.set(CTX_HEADER, ctxId);
      if (extra.pageToken) headers.set(WORKER_PAGE_TOKEN_HEADER, extra.pageToken);
      if (extra.grantPageToken) headers.set(WORKER_GRANT_PAGE_TOKEN_HEADER, extra.grantPageToken);
      if (extra.experiment && site.experiment)
        headers.set(ARM_HEADER, `${site.experiment.name}:${extra.experiment.arm}`);
      if (extra.form) {
        headers.set("content-type", "application/x-www-form-urlencoded");
        headers.set("origin", url.origin);
      }
      // One deadline and one byte cap for headers *and* body: a worker must not hold a request
      // context (or Node memory) open with a never-ending stream.
      const abort = new AbortController();
      const { res, body } = await withTimeout(
        (async () => {
          const res = await pool.fetch(
            artifactId,
            new Request(
              url,
              extra.form
                ? { method: "POST", headers, body: extra.form.toString() }
                : { method: "GET", headers },
            ),
            extra.scope,
          );
          return { res, body: await readCapped(res.body, MAX_RENDER_BYTES, abort.signal) };
        })(),
        opts.renderTimeoutMs ?? 10_000,
        () => {
          abort.abort();
          // Body cancellation does not stop worker computation. Dispose the offending
          // instance so workerd cannot keep it alive after the gateway returns 504.
          void pool
            .evictScope(artifactId, extra.scope)
            .catch(() =>
              log({ level: "error", msg: "timed-out theme instance could not be disposed" }),
            );
        },
      );
      const ctx = registry.get(ctxId, artifactId);
      return {
        status: res.status,
        headers: workerResponseHeaders(res.headers),
        rawHeaders: res.headers,
        body,
        pageModels: { anyPrivate: ctx?.anyPrivate ?? false, minMaxAge: ctx?.minMaxAge ?? null },
        validUntilMs: ctx?.validUntilMs ?? null,
        tags: [...(ctx?.tags ?? [])],
        subrequests: ctx?.subrequests ?? 0,
      };
    } finally {
      registry.close(ctxId);
    }
  }

  type RenderedPage = { r: Awaited<ReturnType<typeof render>>; cacheable: boolean };

  async function enrolment(
    site: Site,
    headers: Headers,
    ask: "enrol" | "enrolled" = "enrol",
  ): Promise<Assignment | undefined> {
    const running = site.experiment;
    if (!running || site.preview || !opts.experiments) return undefined;
    const subject = experimentSubject(headers);
    if (!subject) return undefined;
    try {
      const a = await opts.experiments[ask](site, subject);
      if (!a) return undefined;
      if (a.experiment_id === running.id && a.version === running.version) return a;
      log({
        level: "warn",
        msg: "experiment answer for another experiment",
        tenant: site.tenant_id,
      });
    } catch (err) {
      log({
        level: "warn",
        msg: "experiment enrolment failed",
        tenant: site.tenant_id,
        err: String(err),
      });
    }
    return undefined;
  }

  function themeArm(site: Site, assignment: Assignment | undefined) {
    const arm = site.experiment?.theme_arm;
    return arm && assignment?.arm === arm.arm ? arm : undefined;
  }

  function themeHeaders(
    m: ArtifactManifest,
    look: Look | null,
    site: Site,
    port: string,
  ): Record<string, string> {
    const csp = contentSecurityPolicy("theme", {
      scriptHashes: m.csp.script_hashes,
      styleHashes: look ? [...m.csp.style_hashes, look.cspSource] : m.csp.style_hashes,
      checkoutOrigin: `${scheme}://checkout.${site.shop_host}${port}`,
      // A21: only the admin may frame a preview; shops are never framed.
      frameAncestors: site.preview && opts.adminOrigin ? opts.adminOrigin : undefined,
    });
    return {
      ...securityHeaders("theme", csp),
      "speculation-rules": '"/_p/speculation-rules.json"',
    };
  }

  /**
   * `prefix` is the locale prefix the visitor used (`/cs`) when `url` is the unprefixed page:
   * a 404 looks up redirects as the visitor typed the URL first, then unprefixed with the
   * target kept in the visitor's locale.
   */
  async function renderTheme(
    site: Site,
    url: URL,
    req: Request,
    port: string,
    prefix = "",
  ): Promise<Response> {
    if (isPlatformPath(url.pathname)) return text(404, "Not found");
    if (req.method !== "GET" && req.method !== "HEAD")
      return text(405, "Method not allowed", { allow: "GET, HEAD" });
    // A20: counted before the cache, without identifiers (template + day only). Not previews.
    if (req.method === "GET" && !site.preview) opts.counters?.page(site, templateOf(url.pathname));
    if (!site.theme_artifact)
      return text(503, "This shop has not been published yet", { "retry-after": "60" });
    const normalized = normalizeUrl(url);
    const verdict = requestVerdict({
      method: req.method,
      url: normalized,
      origin: "shop",
      preview: Boolean(site.preview),
      headers: req.headers,
    });
    const assignment = await enrolment(site, req.headers);
    const arm = themeArm(site, assignment);
    const artifact = arm?.artifact ?? site.theme_artifact;
    const look = lookOf(arm ? arm.look : site.look, site.tenant_id);
    const m = await manifest(artifact);
    // Theme workers get the theme bindings only; a checkout artifact never runs as a theme.
    if (m.kind !== "theme") throw new Error(`artifact ${artifact} is not a theme`);
    const key = [
      site.tenant_id,
      site.market_id,
      site.locale,
      artifact,
      ...(look ? [look.cspSource] : []),
      ...(assignment
        ? [`exp:${assignment.experiment_id}:${assignment.version}:${assignment.arm}`]
        : []),
      normalized.host,
      normalized.pathname + normalized.search,
    ].join("|");

    const respond = (
      status: number,
      headers: Headers,
      body: Uint8Array<ArrayBuffer> | null,
      cacheState: string,
      cacheable: boolean,
      subrequests?: number,
    ) => {
      const h = new Headers(headers);
      for (const [k, v] of Object.entries(themeHeaders(m, look, site, port))) h.set(k, v);
      // The edge holds the shared copy; browsers always revalidate so a purge takes effect at once.
      h.set(
        "cache-control",
        cacheable ? `${assignment ? "private" : "public"}, max-age=0, must-revalidate` : "no-store",
      );
      h.set("x-edge-cache", cacheState);
      // Page-model fan-out of this render (read by the gates as an N+1 signal).
      if (subrequests !== undefined) h.set("x-edge-subrequests", String(subrequests));
      return new Response(req.method === "HEAD" ? null : body, { status, headers: h });
    };

    const store = async (): Promise<RenderedPage> => {
      const gen = cache.generation;
      const rendered = await render(artifact, normalized, site, {
        scope: site.tenant_id,
        experiment: assignment,
      });
      const framed =
        site.preview && opts.adminOrigin && req.headers.get("sec-fetch-dest") !== "document";
      const added = `${look?.style ?? ""}${framed ? LOOK_PREVIEW_TAG : ""}`;
      const r = added ? { ...rendered, body: inHead(rendered.body, added) } : rendered;
      const rv = responseVerdict({
        status: r.status,
        headers: r.rawHeaders,
        pageModels: r.pageModels,
      });
      const holds = Date.now() < (r.validUntilMs ?? Infinity);
      const cacheable = verdict.cache && "ttl" in rv && holds;
      // A page that stopped being cacheable must not keep being served stale.
      if (!cacheable) cache.delete(key);
      if (cacheable) {
        cache.set(
          key,
          {
            status: r.status,
            headers: [...r.headers],
            body: r.body,
            storedAt: Date.now(),
            ttlMs: rv.ttl * 1000,
            validUntilMs: r.validUntilMs,
            tags: r.tags,
            tenantId: site.tenant_id,
          },
          gen,
        ); // dropped if a purge happened while this render was in flight
      }
      return { r, cacheable };
    };

    const current = () => {
      const flying = inflight.get(key);
      return flying?.generation === cache.generation ? flying.page : undefined;
    };
    const lead = () => {
      const page = store().finally(() => {
        if (inflight.get(key)?.page === page) inflight.delete(key);
      });
      inflight.set(key, { generation: cache.generation, page });
      return page;
    };
    const miss = async () => {
      const leader = current();
      if (!leader) return lead();
      const shared = await leader.catch(() => null);
      return shared?.cacheable ? shared : store();
    };

    if (verdict.cache) {
      const hit = cache.get(key);
      if (hit) {
        if (!hit.fresh && !current())
          lead().catch((err) =>
            log({ level: "error", msg: "revalidation failed", err: String(err) }),
          );
        return respond(
          hit.entry.status,
          new Headers(hit.entry.headers),
          hit.entry.body,
          hit.fresh ? "HIT" : "STALE",
          true,
        );
      }
    }
    const { r, cacheable } = await (verdict.cache ? miss() : store());
    if (r.status === 404) {
      const redirect =
        (prefix ? await redirectFor(site, `${prefix}${url.pathname}`) : null) ??
        (await redirectFor(site, url.pathname + url.search, prefix));
      if (redirect) return redirect;
    }
    return respond(
      r.status,
      r.headers,
      r.body,
      verdict.cache ? "MISS" : "BYPASS",
      cacheable,
      r.subrequests,
    );
  }

  /** Spec §9.5: a page the theme does not know may have a merchant-defined redirect. */
  async function redirectFor(site: Site, path: string, prefix = ""): Promise<Response | null> {
    const query = new URLSearchParams({ path });
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/redirects/resolve?${query}`, {
        headers: apiHeaders(site, { accept: "application/json" }),
      }),
    ).catch(() => null);
    if (!res?.ok) return null;
    const r = (await res.json().catch(() => null)) as { to_path?: unknown; code?: unknown } | null;
    const to = r?.to_path;
    // Same-shop paths only (the API enforces it too): never an open redirect.
    if (typeof to !== "string" || !SAME_SHOP_PATH.test(to)) return null;
    // Keep the visitor's locale unless the rule already targets a localized path.
    const localized = !prefix || to === prefix || to.startsWith(`${prefix}/`);
    return new Response(null, {
      status: r?.code === 302 ? 302 : 301,
      headers: {
        location: localized ? to : `${prefix}${to === "/" ? "" : to}`,
        "cache-control": "no-store",
      },
    });
  }

  // --- platform routes (/_p/*) ---------------------------------------------------------------

  // Local dev also serves the shops over https (Caddy tls internal) while the canonical scheme
  // stays http; production is https-only, so this only ever widens http → https.
  const isOrigin = (origin: string, host: string, port: string) =>
    origin === `${scheme}://${host}${port}` ||
    (scheme === "http" && origin === `https://${host}${port}`);

  function sameOrigin(req: Request, host: string, port: string) {
    const origin = req.headers.get("origin");
    if (origin) return isOrigin(origin, host, port);
    return req.headers.get("sec-fetch-site") === "same-origin";
  }

  function sameOriginFetch(req: Request, host: string, port: string) {
    if (req.headers.get("sec-fetch-site") !== "same-origin") return false;
    const origin = req.headers.get("origin");
    return origin === null || isOrigin(origin, host, port);
  }

  async function readJsonBody(req: Request, max: number): Promise<ArrayBuffer | Response> {
    if (!(req.headers.get("content-type") ?? "").startsWith("application/json")) {
      return problem(415, "unsupported_media_type", "expected application/json");
    }
    const body = await readCapped(req.body, max).catch(() => null);
    return body ? body.buffer : problem(413, "payload_too_large", `body over ${max} bytes`);
  }

  const cartCookie = (token: string) =>
    `${SHOP_CART_COOKIE}=${token}; Path=/_p; HttpOnly; Secure; SameSite=Lax; Max-Age=2592000`;

  const sessionCookie = (token: string) =>
    `${SESSION_COOKIE}=${token}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=${SESSION_MAX_AGE}`;

  const googleCookie = (token: string) =>
    `${GOOGLE_COOKIE}=${token}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=1800`;

  /** A cookie value that must look like one of our 64-hex capabilities. */
  const capabilityCookie = (req: Request, name: string) => {
    const v = readCookie(req.headers, name);
    return v && TOKEN_RE.test(v) ? v : undefined;
  };

  async function accountProxy(
    site: Site,
    req: Request,
    rest: string,
    host: string,
    port: string,
    clientIp: string | undefined,
  ): Promise<Response> {
    const op = ACCOUNT_OPS.find((o) => o.method === req.method && o.path.test(rest));
    if (!op) return problem(404, "not_found", "unknown account operation");
    if (!sameOriginFetch(req, host, port))
      return problem(403, "cross_origin", "cross-origin request");
    let body: ArrayBuffer | undefined;
    if (req.method === "POST" || req.method === "PUT") {
      const b = await readJsonBody(req, MAX_JSON_BODY);
      if (b instanceof Response) return b;
      body = b;
    }
    const session = capabilityCookie(req, SESSION_COOKIE);
    const google = capabilityCookie(req, GOOGLE_COOKIE);
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/customer${rest}`, {
        method: req.method,
        headers: apiHeaders(site, {
          ...(body ? { "content-type": "application/json" } : {}),
          ...(session ? { "x-customer-session": session } : {}),
          ...(google ? { "x-google-browser": google } : {}),
          ...(clientIp ? { "x-client-ip": clientIp } : {}),
        }),
        body,
      }),
    );
    const headers = new Headers({ "cache-control": "no-store" });
    const type = res.headers.get("content-type");
    if (type) headers.set("content-type", type);
    const minted = res.headers.get("x-session-token");
    if (minted && TOKEN_RE.test(minted)) headers.append("set-cookie", sessionCookie(minted));
    else if (res.headers.get("x-session-clear") === "1" || res.status === 401)
      headers.append("set-cookie", CLEAR_SESSION_COOKIE);
    // 30 days sliding (§5.4): every successful use renews the cookie too.
    else if (res.ok && session) headers.append("set-cookie", sessionCookie(session));
    const attempt = res.headers.get("x-google-browser");
    if (attempt && TOKEN_RE.test(attempt)) headers.append("set-cookie", googleCookie(attempt));
    return new Response(res.status === 204 ? null : await res.arrayBuffer(), {
      status: res.status,
      headers: withRetryAfter(res, headers),
    });
  }

  async function checkoutProxy(
    site: Site,
    req: Request,
    apiPath: string,
    rest: string,
    ops: { method: string; path: RegExp }[],
    host: string,
    port: string,
    clientIp: string | undefined,
    credential: Record<string, string>,
  ): Promise<Response> {
    if (!ops.some((o) => o.method === req.method && o.path.test(rest)))
      return problem(404, "not_found", "unknown checkout operation");
    if (req.method !== "GET" && !sameOrigin(req, host, port))
      return problem(403, "cross_origin", "cross-origin request");
    const key = req.headers.get("idempotency-key");
    if (key !== null && !IDEMPOTENCY_KEY_RE.test(key))
      return problem(400, "invalid_idempotency_key", "1-255 visible ASCII characters");
    let body: ArrayBuffer | undefined;
    if (req.method === "POST" || req.method === "PUT") {
      const b = await readJsonBody(req, MAX_JSON_BODY);
      if (b instanceof Response) return b;
      body = b;
    }
    // A20: place-order links a consented visitor's purchase to their analytics session and
    // (WP20) to the ad platforms; the API resolves both consents from its records.
    const query = rest === "/pickup-points" ? new URL(req.url).search : "";
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1${apiPath}${rest}${query}`, {
        method: req.method,
        headers: apiHeaders(site, {
          ...(body ? { "content-type": "application/json" } : {}),
          ...credential,
          ...consentSubject(req),
          ...(clientIp ? { "x-client-ip": clientIp } : {}),
          ...(key ? { "idempotency-key": key } : {}),
        }),
        body,
      }),
    );
    const headers = new Headers({
      "content-type": res.headers.get("content-type") ?? "application/json",
      "cache-control": "no-store",
      "referrer-policy": "no-referrer",
    });
    const replayed = res.headers.get("idempotent-replayed");
    if (replayed) headers.set("idempotent-replayed", replayed);
    return new Response(await res.arrayBuffer(), {
      status: res.status,
      headers: withRetryAfter(res, headers),
    });
  }

  /**
   * The fake gateway's "provider page" (`PAYMENTS_FAKE=1`, local and e2e only): Succeed/Fail
   * buttons whose outcome the API signs and processes like a provider webhook. Plain HTML,
   * no script; afterwards back to the order page (`?return=/o/<token>`, nothing else).
   */
  async function fakePay(
    site: Site,
    req: Request,
    url: URL,
    attempt: string,
    from: { host: string; port: string } | SameOriginSite,
  ): Promise<Response> {
    if (!UUID_RE.test(attempt)) return text(404, "Not found");
    const shop = "host" in from ? null : from;
    const api = `${opts.apiOrigin}/storefront/v1/checkout/fake-pay/${attempt}`;
    const cart = capabilityCookie(req, shop ? SAME_ORIGIN_CART_COOKIE : CHECKOUT_CART_COOKIE);
    if (shop && !cart)
      return new Response(null, { status: 403, headers: { "cache-control": "no-store" } });
    const payer: Record<string, string> = cart ? { "x-cart-token": cart } : {};
    const ret = url.searchParams.get("return") ?? "";
    const back = (shop ? isOrderPage(ret) : ORDER_PAGE_RE.test(ret)) ? ret : "/";
    const token = shop ? pageToken(opts.pageTokenSecret, shop.shopOrigin, cart) : undefined;
    if (req.method === "POST") {
      let outcome: string | null;
      if ("host" in from) {
        if (!sameOrigin(req, from.host, from.port))
          return problem(403, "cross_origin", "cross-origin request");
        const raw = await readCapped(req.body, MAX_JSON_BODY).catch(() => null);
        if (!raw) return problem(413, "payload_too_large", `body over ${MAX_JSON_BODY} bytes`);
        outcome = new URLSearchParams(new TextDecoder().decode(raw)).get("outcome");
      } else {
        const form = await navigationForm(from, req);
        if (form instanceof Response) return form;
        if (!verifyPageToken(opts.pageTokenSecret, from.shopOrigin, cart, form.get("_pt")))
          return new Response(null, { status: 403, headers: { "cache-control": "no-store" } });
        outcome = form.get("outcome");
      }
      if (outcome !== "succeeded" && outcome !== "failed")
        return problem(400, "invalid_outcome", "outcome must be succeeded or failed");
      const res = await upstream(
        new Request(api, {
          method: "POST",
          headers: apiHeaders(site, { "content-type": "application/json", ...payer }),
          body: JSON.stringify({ outcome }),
        }),
      );
      await res.body?.cancel();
      if (!res.ok && res.status !== 409) return text(res.status, "Payment could not be processed");
      return new Response(null, {
        status: 303,
        headers: { location: back, "cache-control": "no-store", "referrer-policy": "no-referrer" },
      });
    }
    if (req.method !== "GET" && req.method !== "HEAD")
      return text(405, "Method not allowed", { allow: "GET, POST" });
    const res = await upstream(new Request(api, { headers: apiHeaders(site, payer) }));
    if (!res.ok) {
      await res.body?.cancel();
      return text(res.status === 404 || res.status === 403 ? res.status : 502, "Not found");
    }
    const p = (await res.json()) as {
      order_number?: unknown;
      amount?: { formatted?: unknown };
      status?: unknown;
    };
    const esc = (v: unknown) =>
      String(v ?? "").replace(
        /[&<>"']/g,
        (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c] ?? c,
      );
    const action = `/_p/fake-pay/${attempt}${back === "/" ? "" : `?return=${back}`}`;
    const pending = p.status === "pending";
    const html = `<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex"><title>Test payment</title>
<style>body{font:16px/1.5 system-ui,sans-serif;max-width:32rem;margin:3rem auto;padding:0 1rem}button{font:inherit;min-height:2.75rem;padding:0 1.25rem;margin:0 .5rem .5rem 0;border-radius:.5rem;border:1px solid #1b1f2a;cursor:pointer}.ok{background:#1b6e3a;color:#fff}:focus-visible{outline:3px solid #2b5aa8;outline-offset:2px}</style>
<main><h1>Test payment</h1><p>Fake payment gateway (local and test environments only).</p>
<p>Order <strong>${esc(p.order_number)}</strong>: <strong>${esc(p.amount?.formatted)}</strong></p>
${
  pending
    ? `<form method="post" action="${esc(action)}">${token ? `<input type="hidden" name="_pt" value="${esc(token)}">` : ""}<button class="ok" name="outcome" value="succeeded">Pay</button><button name="outcome" value="failed">Fail the payment</button></form>`
    : `<p role="status">This payment is ${esc(p.status)}.</p><p><a href="${esc(back)}">Back to the order</a></p>`
}</main></html>`;
    return new Response(req.method === "HEAD" ? null : html, {
      headers: {
        "content-type": "text/html; charset=utf-8",
        "cache-control": "no-store",
        // `same-origin`, not `no-referrer`: with the latter the form post carries `Origin: null`
        // and fails the CSRF check; the URL (order token) still never leaves the origin.
        "referrer-policy": "same-origin",
        "content-security-policy":
          "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
        "x-content-type-options": "nosniff",
      },
    });
  }

  async function consentProxy(
    site: Site,
    req: Request,
    host: string,
    port: string,
    clientIp: string | undefined,
  ): Promise<Response> {
    if (req.method !== "GET" && req.method !== "POST")
      return text(405, "Method not allowed", { allow: "GET, POST" });
    let body: ArrayBuffer | undefined;
    if (req.method === "POST") {
      if (!sameOrigin(req, host, port)) return problem(403, "cross_origin", "cross-origin request");
      const b = await readJsonBody(req, MAX_JSON_BODY);
      if (b instanceof Response) return b;
      body = b;
    }
    const subject = readCookie(req.headers, CONSENT_ID_COOKIE);
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/consent`, {
        method: req.method,
        headers: apiHeaders(site, {
          ...(body ? { "content-type": "application/json" } : {}),
          ...(subject && CONSENT_ID_RE.test(subject) ? { "x-consent-subject": subject } : {}),
          ...(clientIp ? { "x-client-ip": clientIp } : {}),
        }),
        body,
      }),
    );
    const headers = new Headers({
      "content-type": res.headers.get("content-type") ?? "application/json",
      "cache-control": "no-store",
    });
    const minted = res.headers.get("x-consent-subject");
    const summary = res.headers.get("x-consent-summary");
    const scope = `Domain=${site.shop_host}; Path=/; Secure; SameSite=Lax`;
    const chose = res.ok && req.method === "POST";
    if (chose)
      for (const s of [subject, minted])
        if (s && CONSENT_ID_RE.test(s)) opts.experiments?.forget(site.tenant_id, s);
    if (chose && minted && CONSENT_ID_RE.test(minted))
      headers.append(
        "set-cookie",
        `${CONSENT_ID_COOKIE}=${minted}; ${scope}; Max-Age=${CONSENT_ID_MAX_AGE}; HttpOnly`,
      );
    if (chose && summary !== null && CONSENT_SUMMARY_RE.test(summary))
      headers.append(
        "set-cookie",
        `${CONSENT_COOKIE}=${encodeURIComponent(summary)}; ${scope}; Max-Age=${CONSENT_MAX_AGE}`,
      );
    if (chose)
      headers.append(
        "set-cookie",
        res.headers.get("x-consent-experiments") === "1"
          ? `${EXPERIMENTS_COOKIE}=1; ${scope}; Max-Age=${CONSENT_ID_MAX_AGE}; HttpOnly`
          : `${EXPERIMENTS_COOKIE}=; ${scope}; Max-Age=0; HttpOnly`,
      );
    return new Response(await res.arrayBuffer(), {
      status: res.status,
      headers: withRetryAfter(res, headers),
    });
  }

  async function cartProxy(
    site: Site,
    req: Request,
    rest: string,
    host: string,
    port: string,
  ): Promise<Response> {
    const op = CART_OPS.find((o) => o.method === req.method && o.path.test(rest));
    if (!op) return problem(404, "not_found", "unknown cart operation");
    if (req.method !== "GET" && !sameOrigin(req, host, port))
      return problem(403, "cross_origin", "cross-origin request");

    // Idempotency-Key (§8.1): the API runs a keyed cart mutation once and replays it after. A
    // malformed key is refused, never silently dropped (a retry would then apply twice).
    const key = req.headers.get("idempotency-key");
    if (key !== null && !IDEMPOTENCY_KEY_RE.test(key))
      return problem(400, "invalid_idempotency_key", "1-255 visible ASCII characters");
    let body: ArrayBuffer | undefined;
    if (req.method === "POST" || req.method === "PATCH") {
      const b = await readJsonBody(req, MAX_JSON_BODY);
      if (b instanceof Response) return b;
      body = b;
    }
    let token = readCookie(req.headers, SHOP_CART_COOKIE);
    if (token && !TOKEN_RE.test(token)) token = undefined;
    let setCookie: string | undefined;

    if (!token) {
      if (req.method === "GET")
        return Response.json(EMPTY_CART, { headers: { "cache-control": "no-store" } });
      // First write creates the cart; the API mints the 256-bit capability and stores its hash.
      const created = await upstream(
        new Request(`${opts.apiOrigin}/storefront/v1/cart`, {
          method: "POST",
          headers: apiHeaders(site),
        }),
      );
      if (created.status === 409)
        return new Response(await created.arrayBuffer(), {
          status: 409,
          headers: { "content-type": "application/problem+json", "cache-control": "no-store" },
        });
      const minted = created.headers.get("x-cart-token");
      if (!created.ok || !minted || !TOKEN_RE.test(minted))
        return problem(502, "cart_unavailable", "could not create a cart");
      token = minted;
      setCookie = cartCookie(token);
    }

    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/cart${rest}`, {
        method: req.method,
        headers: apiHeaders(site, {
          "x-cart-token": token,
          ...(body ? { "content-type": "application/json" } : {}),
          ...(key ? { "idempotency-key": key } : {}),
          // A20: the API records add-to-cart for a consented visitor (server-resolved).
          ...consentSubject(req),
        }),
        body,
      }),
    );
    const headers = new Headers({
      "content-type": res.headers.get("content-type") ?? "application/json",
      "cache-control": "no-store",
    });
    const replayed = res.headers.get("idempotent-replayed");
    if (replayed) headers.set("idempotent-replayed", replayed);
    if (setCookie) headers.append("set-cookie", setCookie);
    // The API answers 404 only for a cart it does not know (line/coupon errors are 422).
    if (res.status === 404 && !setCookie) {
      // Unknown, expired or rotated (handed off) cart: forget the capability.
      headers.append("set-cookie", CLEAR_CART_COOKIE);
      if (req.method === "GET") return Response.json(EMPTY_CART, { headers });
    } else if (res.ok && !setCookie) {
      // Expiry counts from the last use (§10.3): every successful use renews the cookie.
      headers.append("set-cookie", cartCookie(token));
    }
    return new Response(await res.arrayBuffer(), {
      status: res.status,
      headers: withRetryAfter(res, headers),
    });
  }

  async function checkoutStart(
    site: Site,
    req: Request,
    host: string,
    port: string,
  ): Promise<Response> {
    if (req.method !== "POST") return text(405, "Method not allowed", { allow: "POST" });
    if (!sameOrigin(req, host, port)) return problem(403, "cross_origin", "cross-origin request");
    const token = readCookie(req.headers, SHOP_CART_COOKIE);
    if (!token || !TOKEN_RE.test(token))
      return new Response(null, {
        status: 303,
        headers: { location: "/", "cache-control": "no-store" },
      });
    // The API revokes the shop capability and mints a single-use, 60 s handoff token (A1, A4).
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/cart/handoff`, {
        method: "POST",
        headers: apiHeaders(site, { "x-cart-token": token, ...consentSubject(req) }),
      }),
    );
    const h = res.ok ? ((await res.json()) as { token?: unknown }).token : undefined;
    if (typeof h !== "string" || !TOKEN_RE.test(h)) {
      return new Response(null, {
        status: 303,
        headers: { location: "/", "cache-control": "no-store" },
      });
    }
    const checkoutHost = `checkout.${site.shop_host}`;
    const language = site.locales.length > 1 ? `&${LANGUAGE_PARAM}=${site.locale}` : "";
    const headers = new Headers({
      location: `${scheme}://${checkoutHost}${port}/start?h=${h}${language}`,
      "cache-control": "no-store",
      "referrer-policy": "no-referrer",
    });
    // The API rotated the capability (A4); the shop-side token is dead now.
    headers.append("set-cookie", CLEAR_CART_COOKIE);
    const digest = handoffDigest(h);
    headers.append("set-cookie", handoffCookie(site.shop_host, digest, digest, 120));
    return new Response(null, { status: 303, headers });
  }

  const sameOriginCartCookie = (token: string) =>
    `${SAME_ORIGIN_CART_COOKIE}=${token}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=86400`;

  async function navigationForm(
    site: SameOriginSite,
    req: Request,
    maxBytes = MAX_JSON_BODY,
  ): Promise<URLSearchParams | Response> {
    if (req.method !== "POST") return text(405, "Method not allowed", { allow: "POST" });
    const admitted =
      req.headers.get("origin") === site.shopOrigin &&
      req.headers.get("sec-fetch-site") === "same-origin" &&
      admitNavigation(req.headers) === "navigation";
    if (!admitted)
      return new Response(null, { status: 403, headers: { "cache-control": "no-store" } });
    const media = (req.headers.get("content-type") ?? "").split(";")[0]?.trim().toLowerCase();
    if (media !== "application/x-www-form-urlencoded")
      return problem(415, "unsupported_media_type", "expected application/x-www-form-urlencoded");
    const raw = await readCapped(req.body, maxBytes).catch(() => null);
    if (!raw) return problem(413, "payload_too_large", `body over ${maxBytes} bytes`);
    return new URLSearchParams(new TextDecoder().decode(raw));
  }

  async function sameOriginStart(site: SameOriginSite, req: Request): Promise<Response> {
    const form = await navigationForm(site, req);
    if (form instanceof Response) return form;
    const backToShop = () =>
      new Response(null, { status: 303, headers: { location: "/", "cache-control": "no-store" } });
    const shopCart = capabilityCookie(req, SHOP_CART_COOKIE);
    if (!shopCart) return backToShop();
    return startCheckout(site, req, shopCart, backToShop);
  }

  async function startCheckout(
    site: SameOriginSite,
    req: Request,
    shopCart: string,
    backToShop: () => Response,
  ): Promise<Response> {
    const previous = capabilityCookie(req, SAME_ORIGIN_CART_COOKIE);
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/cart/checkout`, {
        method: "POST",
        headers: apiHeaders(site, {
          "x-cart-token": shopCart,
          "content-type": "application/json",
          ...consentSubject(req),
        }),
        body: JSON.stringify(previous ? { previous } : {}),
      }),
    );
    if (!res.ok) {
      await res.body?.cancel();
      return backToShop();
    }
    const token = ((await res.json().catch(() => null)) as { cart_token?: unknown } | null)
      ?.cart_token;
    if (typeof token !== "string" || !TOKEN_RE.test(token)) return backToShop();
    const headers = new Headers({
      location: "/checkout",
      "cache-control": "no-store",
      "set-cookie": sameOriginCartCookie(token),
    });
    rememberLanguage(site, headers);
    return new Response(null, { status: 303, headers });
  }

  async function checkoutNavigation(
    site: SameOriginSite,
    req: Request,
  ): Promise<{ cart: string; form: URLSearchParams } | Response> {
    const form = await navigationForm(site, req);
    if (form instanceof Response) return form;
    const cart = capabilityCookie(req, SAME_ORIGIN_CART_COOKIE);
    const names = [...form.keys()];
    if (
      !cart ||
      new Set(names).size !== names.length ||
      !verifyPageToken(opts.pageTokenSecret, site.shopOrigin, cart, form.get("_pt"))
    )
      return new Response(STALE_CHECKOUT_PAGE, {
        status: 403,
        headers: { "content-type": "text/html; charset=utf-8" },
      });
    return { cart, form };
  }

  async function draftPage(
    site: SameOriginSite,
    req: Request,
    query: string,
    form: URLSearchParams,
    status: number,
  ): Promise<Response> {
    const page = await renderCheckout(
      site,
      req,
      new URL(`/checkout?${query}`, site.shopOrigin),
      form,
    );
    return new Response(page.body, {
      status: page.ok ? status : page.status,
      headers: page.headers,
    });
  }

  async function checkoutForm(
    site: SameOriginSite,
    req: Request,
    { step, build }: CheckoutForm,
  ): Promise<Response> {
    const posted = await checkoutNavigation(site, req);
    if (posted instanceof Response) return posted;
    const { cart, form } = posted;
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/checkout/details`, {
        method: "POST",
        headers: apiHeaders(site, { "x-cart-token": cart, "content-type": "application/json" }),
        body: JSON.stringify(build(form)),
      }),
    );
    const rotated = res.headers.get("x-cart-token");
    const code = res.status === 422 ? await refusalCode(res) : undefined;
    await res.body?.cancel().catch(() => undefined);
    if (res.status === 204 && rotated && TOKEN_RE.test(rotated))
      return new Response(null, {
        status: 303,
        headers: { location: "/checkout", "set-cookie": sameOriginCartCookie(rotated) },
      });
    if (code) return draftPage(site, req, `edit=${step}&error=${code}`, form, 422);
    const location =
      res.status === 404 || res.status === 409 ? "/checkout" : "/checkout?error=failed";
    return new Response(null, { status: 303, headers: { location } });
  }

  async function identifyStart(site: SameOriginSite, req: Request): Promise<Response> {
    const posted = await checkoutNavigation(site, req);
    if (posted instanceof Response) return posted;
    const account = accountOrigin(site);
    if (!account) return seeOther(IDENTIFY_FAILED);
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/checkout/identify`, {
        method: "POST",
        headers: apiHeaders(site, { "x-cart-token": posted.cart }),
      }),
    );
    if (res.status !== 201) {
      await res.body?.cancel().catch(() => undefined);
      return seeOther(res.status === 404 || res.status === 409 ? "/checkout" : IDENTIFY_FAILED);
    }
    const state = ((await res.json().catch(() => null)) as { state?: unknown } | null)?.state;
    if (!isIdentifyValue(state)) return seeOther(IDENTIFY_FAILED);
    return new Response(null, {
      status: 303,
      headers: {
        location: identifyUrl(account, state, site.shopOrigin),
        "cache-control": "no-store",
        "set-cookie": idtCookie(state),
      },
    });
  }

  async function identifyCallback(site: SameOriginSite, req: Request, url: URL): Promise<Response> {
    if (req.method !== "GET") return text(405, "Method not allowed", { allow: "GET" });
    const params = callbackParameters(url);
    const cart = capabilityCookie(req, SAME_ORIGIN_CART_COOKIE);
    const idt = capabilityCookie(req, IDT_COOKIE);
    if (!params || !cart || !idt) return seeOther(IDENTIFY_FAILED);
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/checkout/identify/callback`, {
        method: "POST",
        headers: apiHeaders(site, { "x-cart-token": cart, "content-type": "application/json" }),
        body: JSON.stringify({ state: params.state, idt, code: params.code }),
      }),
    );
    const rotated = res.headers.get("x-cart-token");
    await res.body?.cancel().catch(() => undefined);
    if (res.status !== 204 || !rotated || !TOKEN_RE.test(rotated)) return seeOther(IDENTIFY_FAILED);
    const headers = new Headers({ location: "/checkout", "cache-control": "no-store" });
    headers.append("set-cookie", sameOriginCartCookie(rotated));
    headers.append("set-cookie", CLEAR_IDT_COOKIE);
    return new Response(null, { status: 303, headers });
  }

  async function placeOrder(site: SameOriginSite, req: Request): Promise<Response> {
    const toCheckout = (headers: Record<string, string> = {}) =>
      new Response(null, { status: 303, headers: { location: "/checkout", ...headers } });
    if (req.method === "GET" || req.method === "HEAD") return toCheckout();
    const posted = await checkoutNavigation(site, req);
    if (posted instanceof Response) return posted;
    const { cart, form } = posted;
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/checkout/place-order`, {
        method: "POST",
        headers: apiHeaders(site, {
          "x-cart-token": cart,
          "content-type": "application/json",
          "idempotency-key": randomUUID(),
          ...consentSubject(req),
        }),
        body: JSON.stringify(placeOrderBody(form)),
      }),
    );
    if (res.status === 202) return confirmPlacement(site, res);
    const rotated = res.headers.get("x-cart-token");
    const refused = res.status === 409 || res.status === 422;
    const code = refused ? await refusalCode(res) : "failed";
    const placed =
      res.status === 201
        ? ((await res.json().catch(() => null)) as { order_id?: unknown } | null)
        : null;
    await res.body?.cancel().catch(() => undefined);
    if (res.status === 201)
      return new Response(null, {
        status: 303,
        headers: {
          location: cleanUrl({ kind: "order", id: placed?.order_id }) ?? "/checkout",
          ...(rotated && TOKEN_RE.test(rotated)
            ? { "set-cookie": sameOriginCartCookie(rotated) }
            : {}),
        },
      });
    if (res.status === 404 || (res.status === 409 && code === "order_already_placed"))
      return toCheckout();
    return draftPage(site, req, `error=${code}`, form, refused ? res.status : 502);
  }

  async function confirmPlacement(site: SameOriginSite, res: Response): Promise<Response> {
    const state = ((await res.json().catch(() => null)) as { state?: unknown } | null)?.state;
    const account = accountOrigin(site);
    if (!account || !isIdentifyValue(state)) return seeOther(PLACEMENT_FAILED);
    return seeOther(placementUrl(account, state, site.shopOrigin));
  }

  async function placementCallback(
    site: SameOriginSite,
    req: Request,
    url: URL,
  ): Promise<Response> {
    if (req.method !== "GET") return text(405, "Method not allowed", { allow: "GET" });
    const params = callbackParameters(url);
    const cart = capabilityCookie(req, SAME_ORIGIN_CART_COOKIE);
    if (!params || !cart) return seeOther(PLACEMENT_FAILED);
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/checkout/placement/callback`, {
        method: "POST",
        headers: apiHeaders(site, {
          "x-cart-token": cart,
          "content-type": "application/json",
          ...consentSubject(req),
        }),
        body: JSON.stringify(params),
      }),
    );
    const rotated = res.headers.get("x-cart-token");
    const placed =
      res.status === 201
        ? ((await res.json().catch(() => null)) as {
            order_id?: unknown;
            as_guest?: unknown;
          } | null)
        : null;
    await res.body?.cancel().catch(() => undefined);
    if (!placed) return seeOther(PLACEMENT_FAILED);
    const headers = new Headers({
      location:
        placed.as_guest === false
          ? (cleanUrl({ kind: "order", id: placed.order_id }) ?? "/checkout")
          : "/checkout",
      "cache-control": "no-store",
    });
    if (rotated && TOKEN_RE.test(rotated))
      headers.append("set-cookie", sameOriginCartCookie(rotated));
    return new Response(null, { status: 303, headers });
  }

  async function sameOriginOrderApi(
    site: SameOriginSite,
    req: Request,
    rest: string,
    host: string,
    port: string,
    clientIp: string | undefined,
  ): Promise<Response> {
    const presented = req.headers.get(CLIENT_PAGE_TOKEN_HEADER);
    const holds = (capability: string | undefined) =>
      verifyPageToken(opts.pageTokenSecret, site.shopOrigin, capability, presented);
    const cart = capabilityCookie(req, SAME_ORIGIN_CART_COOKIE);
    const grant = capabilityCookie(req, LINK_GRANT_COOKIE);
    const credential: Record<string, string> | null =
      cart && holds(cart)
        ? { "x-cart-token": cart }
        : grant && holds(grant)
          ? { [LINK_GRANT_HEADER]: grant }
          : null;
    if (!credential)
      return new Response(null, { status: 403, headers: { "cache-control": "no-store" } });
    return checkoutProxy(
      site,
      req,
      "/orders",
      rest,
      SAME_ORIGIN_ORDER_OPS,
      host,
      port,
      clientIp,
      credential,
    );
  }

  async function sameOriginWithdrawApi(
    site: SameOriginSite,
    req: Request,
    rest: string,
    host: string,
    port: string,
    clientIp: string | undefined,
  ): Promise<Response> {
    const target = SAME_ORIGIN_WITHDRAW_OPS.get(rest);
    if (!target || req.method !== "POST")
      return problem(404, "not_found", "unknown withdrawal operation");
    const grant = capabilityCookie(req, LINK_GRANT_COOKIE);
    const presented = req.headers.get(CLIENT_PAGE_TOKEN_HEADER);
    if (!grant || !verifyPageToken(opts.pageTokenSecret, site.shopOrigin, grant, presented))
      return new Response(null, { status: 403, headers: { "cache-control": "no-store" } });
    return checkoutProxy(
      site,
      req,
      target,
      "",
      [{ method: "POST", path: /^$/ }],
      host,
      port,
      clientIp,
      {
        [LINK_GRANT_HEADER]: grant,
      },
    );
  }

  async function sameOriginCheckoutApi(
    site: SameOriginSite,
    req: Request,
    rest: string,
    host: string,
    port: string,
    clientIp: string | undefined,
  ): Promise<Response> {
    const cart = capabilityCookie(req, SAME_ORIGIN_CART_COOKIE);
    const presented = req.headers.get(CLIENT_PAGE_TOKEN_HEADER);
    if (!verifyPageToken(opts.pageTokenSecret, site.shopOrigin, cart, presented))
      return new Response(null, { status: 403, headers: { "cache-control": "no-store" } });
    return checkoutProxy(
      site,
      req,
      "/checkout",
      rest,
      SAME_ORIGIN_CHECKOUT_OPS,
      host,
      port,
      clientIp,
      cart ? { "x-cart-token": cart } : {},
    );
  }

  async function mcp(site: Site, req: Request, host: string, port: string): Promise<Response> {
    if (!site.assistant_access || !site.theme_artifact || site.preview)
      return problem(404, "not_found", "unknown platform route");
    const origin = req.headers.get("origin");
    if (origin !== null && !isOrigin(origin, host, port))
      return problem(403, "cross_origin", "cross-origin request");
    if (req.method !== "POST") return text(405, "Method not allowed", { allow: "POST" });
    const body = await readJsonBody(req, MAX_JSON_BODY);
    if (body instanceof Response) return body;
    let message: unknown;
    try {
      message = JSON.parse(new TextDecoder().decode(body));
    } catch {
      return problem(400, "invalid_json", "the body is not JSON");
    }
    if (Array.isArray(message)) return problem(400, "batch_not_supported", "send one message");
    const { serveMcp } = await import("./mcp.ts");
    return serveMcp(
      req,
      message,
      {
        origin: site.shopOrigin ?? `${scheme}://${host}${port}`,
        checkoutLanguage: site.locales.length > 1 ? site.locale : null,
      },
      (path, { method = "GET", cart, body } = {}) =>
        upstream(
          new Request(`${opts.apiOrigin}/storefront/v1${path}`, {
            method,
            headers: apiHeaders(site, {
              accept: "application/json",
              ...(cart ? { "x-cart-token": cart } : {}),
              ...(body === undefined ? {} : { "content-type": "application/json" }),
            }),
            ...(body === undefined ? {} : { body: JSON.stringify(body) }),
          }),
        ),
      (err) => log({ level: "warn", msg: "mcp request refused", err: err.message.slice(0, 200) }),
    );
  }

  async function publicProxy(site: Site, req: Request, url: URL, rest: string): Promise<Response> {
    if (req.method !== "GET") return text(405, "Method not allowed", { allow: "GET" });
    if (!STOREFRONT_OPERATIONS.some((o) => o.path.test(rest)))
      return problem(404, "not_found", "unknown public operation");
    const draft = site.preview?.homeToken;
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1${rest}${url.search}`, {
        headers: apiHeaders(site, {
          accept: "application/json",
          ...(draft && { "x-preview-token": draft }),
        }),
      }),
    );
    return new Response(await res.arrayBuffer(), {
      status: res.status,
      headers: withRetryAfter(res, {
        "content-type": res.headers.get("content-type") ?? "application/json",
        "cache-control": "no-store",
      }),
    });
  }

  /**
   * `/_p/recommendations` (WP17, shop origin): the private variant of `/recommendations`. Only
   * here does the API get the visitor's cart capability (cross-sell for the cart) and consent
   * subject (A20: personalization and recently viewed only while its records grant
   * `personalization`); SSR and `/_p/public/*` never carry either, so they stay public. Never
   * cached (A2). Unprefixed only, like the cart (its cookie is `Path=/_p`): `?locale=` picks
   * one of the market's locales instead of a path prefix.
   */
  async function recommendationsProxy(site: Site, req: Request, url: URL): Promise<Response> {
    if (req.method !== "GET") return text(405, "Method not allowed", { allow: "GET" });
    if (url.search.length > MAX_RECOMMENDATIONS_QUERY)
      return problem(414, "uri_too_long", "recommendations query too long");
    const locale = url.searchParams.get("locale");
    const localized = locale && site.locales.includes(locale) ? { ...site, locale } : site;
    const token = readCookie(req.headers, SHOP_CART_COOKIE);
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/recommendations${url.search}`, {
        headers: apiHeaders(localized, {
          accept: "application/json",
          ...(token && TOKEN_RE.test(token) ? { "x-cart-token": token } : {}),
          ...consentSubject(req),
        }),
      }),
    );
    return new Response(await res.arrayBuffer(), {
      status: res.status,
      headers: withRetryAfter(res, {
        "content-type": res.headers.get("content-type") ?? "application/json",
        "cache-control": "private, no-store",
      }),
    });
  }

  async function events(site: Site, req: Request, host: string, port: string): Promise<Response> {
    if (req.method !== "POST") return text(405, "Method not allowed", { allow: "POST" });
    if (!sameOrigin(req, host, port)) return problem(403, "cross_origin", "cross-origin request");
    // sendBeacon posts text/plain; accept both and let the API validate the payload.
    const capped = await readCapped(req.body, MAX_EVENTS_BODY).catch(() => null);
    if (!capped) return problem(413, "payload_too_large", "events batch too large");
    const body = capped.buffer;
    // A20: the API stores events only if this subject's consent records grant `analytics`,
    // and forwards them to ad platforms only if they grant `ads` (WP20).
    await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/events`, {
        method: "POST",
        headers: apiHeaders(site, {
          "content-type": "application/json",
          ...consentSubject(req),
        }),
        body,
      }),
    )
      .then((res) => res.body?.cancel())
      .catch((err) => log({ level: "warn", msg: "events forward failed", err: String(err) }));
    return new Response(null, { status: 204, headers: { "cache-control": "no-store" } });
  }

  /**
   * 303 back to the shop page a plain HTML form was posted from, with `?<param>=<outcome>#<anchor>`
   * for the theme to render. Same shop only (never an open redirect); the query keeps its other
   * parameters.
   */
  function backToPage(
    req: Request,
    host: string,
    port: string,
    param: string,
    outcome: string,
    anchor = param,
  ): Response {
    let back = new URL("/", `${scheme}://${host}${port}`);
    const referer = URL.parse(req.headers.get("referer") ?? "");
    if (referer && referer.host === `${host}${port}`) back = referer;
    back.searchParams.set(param, outcome);
    // `//evil.example/x` is a same-host path but a network-path reference as a Location.
    const path = /^\/(?![/\\])/.test(back.pathname) ? back.pathname : "/";
    return new Response(null, {
      status: 303,
      headers: { location: `${path}${back.search}#${anchor}`, "cache-control": "no-store" },
    });
  }

  /** Newsletter sign-up: same-origin JSON only; double opt-in is the API's job (§11.5). */
  async function newsletter(
    site: Site,
    req: Request,
    host: string,
    port: string,
  ): Promise<Response> {
    if (req.method !== "POST") return text(405, "Method not allowed", { allow: "POST" });
    if (!sameOrigin(req, host, port)) return problem(403, "cross_origin", "cross-origin request");
    // A plain HTML form (works without JS): subscribe, then 303 back to the page it came from
    // with `?newsletter=ok|invalid#newsletter` for the theme to render the outcome.
    if ((req.headers.get("content-type") ?? "").startsWith("application/x-www-form-urlencoded")) {
      const raw = await readCapped(req.body, MAX_JSON_BODY).catch(() => null);
      if (!raw) return problem(413, "payload_too_large", `body over ${MAX_JSON_BODY} bytes`);
      const sent = new URLSearchParams(new TextDecoder().decode(raw));
      const email = sent.get("email") ?? "";
      const section = sent.get("section") ?? "";
      const res = await upstream(
        new Request(`${opts.apiOrigin}/storefront/v1/newsletter/subscribe`, {
          method: "POST",
          headers: apiHeaders(site, { "content-type": "application/json" }),
          body: JSON.stringify({ email }),
        }),
      );
      await res.body?.cancel();
      const outcome = res.ok ? "ok" : "invalid";
      const anchor = SECTION_ID.test(section) ? section : undefined;
      return backToPage(req, host, port, "newsletter", outcome, anchor);
    }
    const body = await readJsonBody(req, MAX_JSON_BODY);
    if (body instanceof Response) return body;
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/newsletter/subscribe`, {
        method: "POST",
        headers: apiHeaders(site, { "content-type": "application/json" }),
        body,
      }),
    );
    return new Response(await res.arrayBuffer(), {
      status: res.status,
      headers: withRetryAfter(res, {
        "content-type": res.headers.get("content-type") ?? "application/json",
        "cache-control": "no-store",
      }),
    });
  }

  /** Watch sign-up is a same-origin shop action; the API owns validation and double opt-in. */
  async function watchSubscribe(
    site: Site,
    req: Request,
    host: string,
    port: string,
  ): Promise<Response> {
    if (req.method !== "POST") return text(405, "Method not allowed", { allow: "POST" });
    if (!sameOrigin(req, host, port)) return problem(403, "cross_origin", "cross-origin request");
    // The product page's plain HTML form (works without JS): 303 back with
    // `?watch=ok|invalid|unavailable#watch`. The target is a price in major units.
    if ((req.headers.get("content-type") ?? "").startsWith("application/x-www-form-urlencoded")) {
      const raw = await readCapped(req.body, MAX_JSON_BODY).catch(() => null);
      if (!raw) return problem(413, "payload_too_large", `body over ${MAX_JSON_BODY} bytes`);
      const form = new URLSearchParams(new TextDecoder().decode(raw));
      const kind = form.get("kind") ?? "";
      const target = kind === "price_drop" ? (form.get("target") ?? "").trim() : "";
      const targetMinor = target ? priceToMinor(target) : undefined;
      if (targetMinor === null) return backToPage(req, host, port, "watch", "invalid");
      const res = await upstream(
        new Request(`${opts.apiOrigin}/storefront/v1/watch/subscribe`, {
          method: "POST",
          headers: apiHeaders(site, { "content-type": "application/json" }),
          body: JSON.stringify({
            variant_id: form.get("variant_id") ?? "",
            kind,
            email: form.get("email") ?? "",
            ...(targetMinor === undefined ? {} : { target_minor: targetMinor }),
          }),
        }),
      );
      await res.body?.cancel();
      // 404: watchdog off or product gone; 4xx: the shopper's input; else a retryable failure.
      const outcome = res.ok
        ? "ok"
        : res.status === 404
          ? "unavailable"
          : res.status === 429 || res.status >= 500
            ? "error"
            : "invalid";
      return backToPage(req, host, port, "watch", outcome);
    }
    const body = await readJsonBody(req, MAX_JSON_BODY);
    if (body instanceof Response) return body;
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/watch/subscribe`, {
        method: "POST",
        headers: apiHeaders(site, { "content-type": "application/json" }),
        body,
      }),
    );
    return new Response(await res.arrayBuffer(), {
      status: res.status,
      headers: withRetryAfter(res, {
        "content-type": res.headers.get("content-type") ?? "application/json",
        "cache-control": "no-store",
      }),
    });
  }

  /** Token actions on the checkout origin. A restore GET only renders a confirmation page;
   * the explicit POST consumes the token, so mail link scanners cannot take the cart. */
  async function flowLink(
    site: Site,
    req: Request,
    url: URL,
    host: string,
    port: string,
  ): Promise<Response> {
    const p = url.pathname;
    const noStore = { "cache-control": "no-store", "referrer-policy": "no-referrer" };
    if (p === "/_p/flows/restore-cart") {
      if (req.method !== "POST") return text(405, "Method not allowed", { allow: "POST" });
      if (!sameOrigin(req, host, port)) return problem(403, "cross_origin", "cross-origin request");
      const raw = await readCapped(req.body, MAX_JSON_BODY).catch(() => null);
      if (!raw) return problem(413, "payload_too_large", `body over ${MAX_JSON_BODY} bytes`);
      const token = new URLSearchParams(new TextDecoder().decode(raw)).get("token") ?? "";
      if (!TOKEN_RE.test(token)) return text(404, "Not found", noStore);
      const res = await upstream(
        new Request(`${opts.apiOrigin}/storefront/v1/flows/restore-cart`, {
          method: "POST",
          headers: apiHeaders(site, { "content-type": "application/json" }),
          body: JSON.stringify({ token }),
        }),
      );
      const data: unknown = res.ok ? await res.json() : null;
      if (
        !res.ok ||
        !data ||
        typeof data !== "object" ||
        !("cart_token" in data) ||
        typeof data.cart_token !== "string" ||
        !TOKEN_RE.test(data.cart_token)
      ) {
        await res.body?.cancel();
        return new Response(null, {
          status: 303,
          headers: { location: "/restore-cart?invalid=1", ...noStore },
        });
      }
      return new Response(null, {
        status: 303,
        headers: {
          location: "/",
          "set-cookie": `${CHECKOUT_CART_COOKIE}=${data.cart_token}; Path=/; HttpOnly; Secure; SameSite=Lax`,
          ...noStore,
        },
      });
    }
    if (p === ORDER_AGAIN_PAGE) {
      if (req.method !== "POST") return text(405, "Method not allowed", { allow: "POST" });
      if (!sameOrigin(req, host, port)) return problem(403, "cross_origin", "cross-origin request");
      const raw = await readCapped(req.body, MAX_JSON_BODY).catch(() => null);
      if (!raw) return problem(413, "payload_too_large", `body over ${MAX_JSON_BODY} bytes`);
      const form = new URLSearchParams(new TextDecoder().decode(raw));
      const token = form.get("token") ?? "";
      if (!TOKEN_RE.test(token)) return text(404, "Not found", noStore);
      const cart = capabilityCookie(req, CHECKOUT_CART_COOKIE);
      const res = await upstream(
        new Request(`${opts.apiOrigin}/storefront/v1/order-again`, {
          method: "POST",
          headers: apiHeaders(site, {
            "content-type": "application/json",
            ...(cart ? { "x-cart-token": cart } : {}),
          }),
          body: JSON.stringify({ token, seen: form.get("seen") ?? "" }),
        }),
      );
      const filled = res.ok
        ? ((await res.json().catch(() => null)) as { cart_token?: unknown } | null)?.cart_token
        : null;
      if (!res.ok) await res.body?.cancel().catch(() => undefined);
      const back = (location: string, cookie: Record<string, string> = {}) =>
        new Response(null, { status: 303, headers: { location, ...cookie, ...noStore } });
      if (typeof filled === "string" && TOKEN_RE.test(filled))
        return back("/", {
          "set-cookie": `${CHECKOUT_CART_COOKIE}=${filled}; Path=/; HttpOnly; Secure; SameSite=Lax`,
        });
      if (res.status === 404) return back("/order-again?invalid=1");
      return back(`/order-again?token=${token}&error=${res.status === 409 ? "changed" : "1"}`);
    }
    if (p === "/_p/watch/confirm") {
      if (req.method !== "POST") return text(405, "Method not allowed", { allow: "POST" });
      if (!sameOrigin(req, host, port)) return problem(403, "cross_origin", "cross-origin request");
      const raw = await readCapped(req.body, MAX_JSON_BODY).catch(() => null);
      if (!raw) return problem(413, "payload_too_large", `body over ${MAX_JSON_BODY} bytes`);
      const token = new URLSearchParams(new TextDecoder().decode(raw)).get("token") ?? "";
      const res = await upstream(
        new Request(`${opts.apiOrigin}/storefront/v1/watch/confirm`, {
          method: "POST",
          headers: apiHeaders(site, { "content-type": "application/json" }),
          body: JSON.stringify({ token }),
        }),
      );
      await res.body?.cancel();
      return new Response(null, {
        status: 303,
        headers: {
          location: res.ok ? "/watch/confirm?done=1" : "/watch/confirm?invalid=1",
          ...noStore,
        },
      });
    }
    if (p === "/watch/unsubscribe") {
      if (req.method !== "GET") return text(405, "Method not allowed", { allow: "GET" });
      const token = url.searchParams.get("token") ?? "";
      if (!TOKEN_RE.test(token)) return text(404, "Not found", noStore);
      const res = await upstream(
        new Request(`${opts.apiOrigin}/storefront/v1/watch/unsubscribe`, {
          method: "POST",
          headers: apiHeaders(site, { "content-type": "application/json" }),
          body: JSON.stringify({ token }),
        }),
      );
      await res.body?.cancel();
      return new Response(null, {
        status: 303,
        headers: { location: "/watch/unsubscribed", ...noStore },
      });
    }
    if (p === "/flows/unsubscribe" || p === "/_p/flows/unsubscribe") {
      const oneClick = p.startsWith("/_p/");
      if (req.method !== (oneClick ? "POST" : "GET"))
        return text(405, "Method not allowed", { allow: oneClick ? "POST" : "GET" });
      const token = url.searchParams.get("token") ?? "";
      if (!TOKEN_RE.test(token)) return text(404, "Not found", noStore);
      const res = await upstream(
        new Request(`${opts.apiOrigin}/storefront/v1/flows/unsubscribe`, {
          method: "POST",
          headers: apiHeaders(site, { "content-type": "application/json" }),
          body: JSON.stringify({ token }),
        }),
      );
      await res.body?.cancel();
      return oneClick
        ? text(res.ok ? 200 : 404, res.ok ? "Unsubscribed" : "Not found", noStore)
        : new Response(null, {
            status: 303,
            headers: { location: "/flows/unsubscribed", ...noStore },
          });
    }
    return text(404, "Not found", noStore);
  }

  /**
   * Newsletter links on the checkout origin (WP18). Tokens are capabilities from the emails:
   * - `POST /_p/newsletter/confirm` (the confirmation page's form, same-origin) → 303 back;
   * - `POST /_p/newsletter/unsubscribe?t=` is the RFC 8058 one-click URL of `List-Unsubscribe`:
   *   the mailbox provider POSTs `List-Unsubscribe=One-Click` from its servers (no cookies,
   *   no Origin), so it is not same-origin checked; the preference page's form posts `t` in the
   *   body and gets a 303 back to the page;
   * - `POST /_p/newsletter/resubscribe` (same-origin form) → a new double opt-in mail;
   * - `GET /_p/newsletter/click?t=&u=&s=`: the API verifies the signature, counts the click and
   *   returns the target, never an arbitrary URL (no open redirect).
   */
  async function newsletterLinks(
    site: Site,
    req: Request,
    url: URL,
    action: string,
    host: string,
    port: string,
  ): Promise<Response> {
    const noStore = { "cache-control": "no-store", "referrer-policy": "no-referrer" };
    const api = (path: string, init?: RequestInit) =>
      upstream(
        new Request(`${opts.apiOrigin}/storefront/v1/newsletter/${path}`, {
          ...init,
          headers: apiHeaders(site, { "content-type": "application/json" }),
        }),
      );
    const back = (location: string) =>
      new Response(null, { status: 303, headers: { location, ...noStore } });
    if (action === "click") {
      if (req.method !== "GET" && req.method !== "HEAD")
        return text(405, "Method not allowed", { allow: "GET" });
      const q = new URLSearchParams();
      for (const k of ["t", "u", "s"]) q.set(k, url.searchParams.get(k) ?? "");
      const res = await api(`click?${q}`);
      const target = res.ok ? ((await res.json()) as { url?: unknown }).url : null;
      if (typeof target !== "string" || !/^https?:\/\//.test(target)) {
        await res.body?.cancel();
        return text(404, "Not found", noStore);
      }
      return new Response(null, { status: 302, headers: { location: target, ...noStore } });
    }
    if (req.method !== "POST") return text(405, "Method not allowed", { allow: "POST" });
    const raw = await readCapped(req.body, MAX_JSON_BODY).catch(() => null);
    if (!raw) return problem(413, "payload_too_large", `body over ${MAX_JSON_BODY} bytes`);
    const form = new URLSearchParams(new TextDecoder().decode(raw));
    if (action === "unsubscribe") {
      const token = url.searchParams.get("t") ?? form.get("t") ?? "";
      const res = await api("unsubscribe", {
        method: "POST",
        body: JSON.stringify({ token }),
      });
      await res.body?.cancel();
      // One-click (RFC 8058): the answer is for a machine; anything else returns to the page.
      if (form.get("List-Unsubscribe") === "One-Click" || !sameOrigin(req, host, port))
        return text(res.ok ? 200 : 404, res.ok ? "Unsubscribed" : "Not found", noStore);
      const tok = /^[0-9a-f]{64}$/.test(token) ? token : "";
      return back(`/newsletter?t=${tok}${res.ok ? "&done=unsubscribed" : ""}`);
    }
    if (!sameOrigin(req, host, port)) return problem(403, "cross_origin", "cross-origin request");
    if (action === "confirm") {
      const token = form.get("token") ?? "";
      const res = await api("confirmation", {
        method: "POST",
        body: JSON.stringify({ token }),
      });
      await res.body?.cancel();
      return back(res.ok ? "/newsletter/confirm?done=1" : "/newsletter/confirm");
    }
    if (action === "resubscribe") {
      const token = form.get("t") ?? "";
      const res = await api("resubscribe", {
        method: "POST",
        body: JSON.stringify({ token }),
      });
      await res.body?.cancel();
      const tok = /^[0-9a-f]{64}$/.test(token) ? token : "";
      return back(`/newsletter?t=${tok}${res.ok ? "&done=resubscribed" : ""}`);
    }
    return problem(404, "not_found", "unknown platform route");
  }

  /**
   * Review form on the checkout origin (WP16): `POST /_p/reviews` (same-origin, plain HTML
   * form, works without JS) → the API → 303 back to `/review` with the outcome. The token is
   * a capability from a review link (single use); it goes back into the page URL only when
   * the submission failed and the link still works.
   */
  async function reviewSubmit(
    site: Site,
    req: Request,
    host: string,
    port: string,
  ): Promise<Response> {
    const noStore = { "cache-control": "no-store", "referrer-policy": "no-referrer" };
    if (req.method !== "POST") return text(405, "Method not allowed", { allow: "POST" });
    if (!sameOrigin(req, host, port)) return problem(403, "cross_origin", "cross-origin request");
    const raw = await readCapped(req.body, MAX_REVIEW_FORM).catch(() => null);
    if (!raw) return problem(413, "payload_too_large", `body over ${MAX_REVIEW_FORM} bytes`);
    const form = new URLSearchParams(new TextDecoder().decode(raw));
    const token = form.get("token") ?? "";
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/reviews`, {
        method: "POST",
        headers: apiHeaders(site, { "content-type": "application/json" }),
        body: JSON.stringify({
          token,
          rating: Number(form.get("rating") ?? 0),
          name: form.get("name") ?? "",
          title: form.get("title") ?? "",
          body: form.get("body") ?? "",
        }),
      }),
    );
    let location = "/review?done=1";
    if (res.status === 404 || !/^[0-9a-f]{64}$/.test(token)) location = "/review";
    else if (!res.ok) {
      const code =
        res.status === 429
          ? "too_many_reviews"
          : res.status === 422
            ? (((await res.json().catch(() => null)) as { code?: unknown } | null)?.code ?? "")
            : "";
      const safe = typeof code === "string" && /^[a-z_]{1,40}$/.test(code) ? code : "failed";
      location = `/review?token=${token}&error=${safe}`;
    }
    await res.body?.cancel().catch(() => undefined);
    return new Response(null, { status: 303, headers: { location, ...noStore } });
  }

  async function platformPage(site: SameOriginSite, req: Request, url: URL): Promise<Response> {
    const res = await platformPageResponse(site, req, url).catch((err: unknown) =>
      unavailable(err, req.url),
    );
    const csp = res.headers.get("content-security-policy");
    const headers = platformPageHeaders(csp, res.ok && isOrderPage(url.pathname));
    for (const [k, v] of Object.entries(headers)) res.headers.set(k, v);
    if (url.searchParams.has(LANGUAGE_PARAM)) rememberLanguage(site, res.headers);
    return res;
  }

  async function platformPageResponse(
    site: SameOriginSite,
    req: Request,
    url: URL,
  ): Promise<Response> {
    const admission = admitNavigation(req.headers);
    if (admission === "refused") return new Response(null, { status: 403 });
    if (admission === "unsupported")
      return new Response(UNSUPPORTED_BROWSER_PAGE, {
        status: 400,
        headers: { "content-type": "text/html; charset=utf-8" },
      });
    if (url.pathname === IDENTIFY_CALLBACK) return identifyCallback(site, req, url);
    if (url.pathname === IDENTIFY_START) return identifyStart(site, req);
    if (url.pathname === PLACEMENT_CALLBACK) return placementCallback(site, req, url);
    if (url.pathname === NEWSLETTER_CLICK) return newsletterClick(site, req, url);
    const ingress = linkIngress(url);
    if (ingress) {
      if (req.method !== "GET") return text(405, "Method not allowed", { allow: "GET" });
      if (ingress.kind === "refuse") return text(404, "Not found");
      return ingress.kind === "exchange"
        ? exchangeLink(site, req, ingress.link)
        : seeOther(ingress.location);
    }
    if (url.pathname.startsWith("/_p/fake-pay/"))
      return fakePay(site, req, url, url.pathname.slice("/_p/fake-pay/".length), site);
    if (url.pathname === REOPEN_LINK_PATH) return reopenLink();
    if (isOrderPage(url.pathname)) return orderPage(site, req, url);
    if (url.pathname === "/withdraw") return withdrawalRequestPage(site, req, url);
    if (url.pathname === "/consent") return consentPage(site, req, url);
    if (url.pathname === "/payment-return") return paymentReturnPage(site, req, url);
    if (url.pathname === WITHDRAWAL_PAGE) return grantPage(site, req, url);
    if (url.pathname === REVIEW_PAGE)
      return req.method === "POST" ? reviewForm(site, req) : grantPage(site, req, url);
    const grantForm = GRANT_FORMS.get(url.pathname);
    if (grantForm && req.method === "POST") return grantFormPost(site, req, grantForm);
    if (GRANT_PAGES.has(url.pathname)) return grantPage(site, req, url);
    if (url.pathname === ORDER_AGAIN_PAGE) return orderAgainPage(site, req, url);
    if (url.pathname === PLACE_ORDER_FORM) return placeOrder(site, req);
    const form = CHECKOUT_FORMS.get(url.pathname);
    if (form) return checkoutForm(site, req, form);
    if (url.pathname !== "/checkout") return text(404, "Not found");
    if (req.method !== "GET" && req.method !== "HEAD")
      return text(405, "Method not allowed", { allow: "GET, HEAD" });
    return renderCheckout(site, req, url);
  }

  const seeOther = (location: string) =>
    new Response(null, { status: 303, headers: { location, "cache-control": "no-store" } });

  const reopenLink = () =>
    new Response(REOPEN_LINK_PAGE, {
      status: 404,
      headers: { "content-type": "text/html; charset=utf-8" },
    });

  async function exchange(
    site: SameOriginSite,
    req: Request,
    link: Link | { kind: "withdrawal_request" },
  ): Promise<{ grant: string; resource: unknown } | null> {
    const previous = capabilityCookie(req, LINK_GRANT_COOKIE);
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/link-grants`, {
        method: "POST",
        headers: apiHeaders(site, { "content-type": "application/json" }),
        body: JSON.stringify(previous ? { link, previous } : { link }),
      }),
    );
    const grant = res.headers.get(LINK_GRANT_HEADER);
    if (res.status !== 201 || !grant || !TOKEN_RE.test(grant)) {
      await res.body?.cancel().catch(() => undefined);
      return null;
    }
    const body = (await res.json().catch(() => null)) as { resource?: unknown } | null;
    return { grant, resource: body?.resource };
  }

  async function exchangeLink(site: SameOriginSite, req: Request, link: Link): Promise<Response> {
    const exchanged = await exchange(site, req, link);
    const location = exchanged && cleanUrl(exchanged.resource);
    if (!exchanged || !location) return seeOther(failedLink(link.kind));
    return new Response(null, {
      status: 303,
      headers: {
        location,
        "cache-control": "no-store",
        "set-cookie": grantCookie(exchanged.grant),
      },
    });
  }

  async function withdrawalRequestPage(
    site: SameOriginSite,
    req: Request,
    url: URL,
  ): Promise<Response> {
    if (req.method !== "GET") return text(405, "Method not allowed", { allow: "GET" });
    if (url.searchParams.has("link")) return renderPlatform(site, req, url, {});
    const exchanged = await exchange(site, req, { kind: "withdrawal_request" });
    if (!exchanged) throw new Error("withdrawal request grant refused");
    const page = await renderPlatform(site, req, url, {
      linkGrant: exchanged.grant,
      grantPageToken: pageToken(opts.pageTokenSecret, site.shopOrigin, exchanged.grant),
    });
    page.headers.append("set-cookie", grantCookie(exchanged.grant));
    return page;
  }

  function consentPage(site: SameOriginSite, req: Request, url: URL): Promise<Response> | Response {
    if (req.method !== "GET" && req.method !== "HEAD")
      return text(405, "Method not allowed", { allow: "GET, HEAD" });
    const subject = readCookie(req.headers, CONSENT_ID_COOKIE);
    return renderPlatform(site, req, url, {
      consentSubject: subject && CONSENT_ID_RE.test(subject) ? subject : undefined,
    });
  }

  function paymentReturnPage(
    site: SameOriginSite,
    req: Request,
    url: URL,
  ): Promise<Response> | Response {
    if (req.method !== "GET" && req.method !== "HEAD")
      return text(405, "Method not allowed", { allow: "GET, HEAD" });
    return renderPlatform(site, req, url, {});
  }

  function grantPage(site: SameOriginSite, req: Request, url: URL): Promise<Response> | Response {
    if (req.method !== "GET" && req.method !== "HEAD")
      return text(405, "Method not allowed", { allow: "GET, HEAD" });
    const linkGrant = capabilityCookie(req, LINK_GRANT_COOKIE);
    return renderPlatform(site, req, url, {
      linkGrant,
      grantPageToken: pageToken(opts.pageTokenSecret, site.shopOrigin, linkGrant),
    });
  }

  function orderAgainPage(
    site: SameOriginSite,
    req: Request,
    url: URL,
  ): Promise<Response> | Response {
    if (req.method !== "GET" && req.method !== "HEAD")
      return text(405, "Method not allowed", { allow: "GET, HEAD" });
    const linkGrant = capabilityCookie(req, LINK_GRANT_COOKIE);
    return renderPlatform(site, req, new URL(`/order-again${url.search}`, site.shopOrigin), {
      linkGrant,
      cartToken: capabilityCookie(req, SHOP_CART_COOKIE),
      grantPageToken: pageToken(opts.pageTokenSecret, site.shopOrigin, linkGrant),
    });
  }

  async function reviewForm(site: SameOriginSite, req: Request): Promise<Response> {
    const form = await navigationForm(site, req, MAX_REVIEW_FORM);
    if (form instanceof Response) return form;
    const grant = capabilityCookie(req, LINK_GRANT_COOKIE);
    const names = [...form.keys()];
    if (
      !grant ||
      new Set(names).size !== names.length ||
      !verifyPageToken(opts.pageTokenSecret, site.shopOrigin, grant, form.get("_pt"))
    )
      return seeOther(REVIEW_PAGE);
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/link-grants/review`, {
        method: "POST",
        headers: apiHeaders(site, {
          "content-type": "application/json",
          [LINK_GRANT_HEADER]: grant,
        }),
        body: JSON.stringify({
          rating: Number(form.get("rating") ?? 0),
          name: form.get("name") ?? "",
          title: form.get("title") ?? "",
          body: form.get("body") ?? "",
        }),
      }),
    );
    const code = res.status === 422 ? await refusalCode(res) : undefined;
    await res.body?.cancel().catch(() => undefined);
    if (res.status === 201) return seeOther(`${REVIEW_PAGE}?done=1`);
    if (res.status === 404) return seeOther(failedLink("review"));
    const error = res.status === 429 ? "too_many_reviews" : (code ?? "failed");
    return seeOther(`${REVIEW_PAGE}?error=${error}`);
  }

  async function grantFormPost(
    site: SameOriginSite,
    req: Request,
    action: GrantForm,
  ): Promise<Response> {
    const form = await navigationForm(site, req);
    if (form instanceof Response) return form;
    const again = action.page === ORDER_AGAIN_PAGE;
    const grant = capabilityCookie(req, LINK_GRANT_COOKIE);
    if (
      !grant ||
      form.getAll("_pt").length !== 1 ||
      !verifyPageToken(opts.pageTokenSecret, site.shopOrigin, grant, form.get("_pt"))
    )
      return seeOther(again ? `${action.page}?error=changed` : action.page);
    const shopCart = again ? capabilityCookie(req, SHOP_CART_COOKIE) : undefined;
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1${action.api}`, {
        method: "POST",
        headers: apiHeaders(site, {
          [LINK_GRANT_HEADER]: grant,
          ...(shopCart ? { "x-cart-token": shopCart } : {}),
          ...(again ? { "content-type": "application/json" } : {}),
        }),
        ...(again ? { body: JSON.stringify({ seen: form.get("seen") ?? "" }) } : {}),
      }),
    );
    if (!res.ok || (action.page !== RESTORE_PAGE && !again)) {
      await res.body?.cancel().catch(() => undefined);
      if (again && res.status === 409) return seeOther(`${action.page}?error=changed`);
      if (res.status === 404) return seeOther(`${action.page}?link=invalid`);
      return seeOther(res.ok ? action.done : `${action.page}?error=1`);
    }
    const restored = ((await res.json().catch(() => null)) as { cart_token?: unknown } | null)
      ?.cart_token;
    if (typeof restored !== "string" || !TOKEN_RE.test(restored))
      return seeOther(`${action.page}?error=1`);
    const started = await startCheckout(site, req, restored, () => seeOther("/"));
    started.headers.append("set-cookie", cartCookie(restored));
    return started;
  }

  async function newsletterClick(site: SameOriginSite, req: Request, url: URL): Promise<Response> {
    const noStore = { "cache-control": "no-store" };
    if (req.method !== "GET") return text(405, "Method not allowed", { allow: "GET" });
    const q = url.searchParams;
    if (q.size !== 3 || !["t", "u", "s"].every((k) => q.getAll(k).length === 1))
      return text(404, "Not found", noStore);
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/newsletter/click${url.search}`, {
        headers: apiHeaders(site, { accept: "application/json" }),
      }),
    );
    const target = res.ok
      ? ((await res.json().catch(() => null)) as { url?: unknown } | null)?.url
      : null;
    if (!res.ok) await res.body?.cancel().catch(() => undefined);
    if (typeof target !== "string" || !/^https?:\/\//.test(target))
      return text(404, "Not found", noStore);
    return new Response(null, { status: 303, headers: { location: target, ...noStore } });
  }

  async function oneClickUnsubscribe(site: SameOriginSite, req: Request, token: string) {
    const noStore = { "cache-control": "no-store" };
    if (req.method !== "POST")
      return text(405, "Method not allowed", { allow: "POST", ...noStore });
    if (!TOKEN_RE.test(token)) return text(404, "Not found", noStore);
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/unsubscribe`, {
        method: "POST",
        headers: apiHeaders(site, { "content-type": "application/json" }),
        body: JSON.stringify({ token }),
      }),
    );
    await res.body?.cancel().catch(() => undefined);
    return text(res.ok ? 200 : 404, res.ok ? "Unsubscribed" : "Not found", noStore);
  }

  async function orderPage(site: SameOriginSite, req: Request, url: URL): Promise<Response> {
    if (req.method !== "GET" && req.method !== "HEAD")
      return text(405, "Method not allowed", { allow: "GET, HEAD" });
    const linkGrant = capabilityCookie(req, LINK_GRANT_COOKIE);
    const cartToken = capabilityCookie(req, SAME_ORIGIN_CART_COOKIE);
    if (!linkGrant && !cartToken) return reopenLink();
    return renderPlatform(site, req, url, {
      linkGrant,
      cartToken,
      pageToken: pageToken(opts.pageTokenSecret, site.shopOrigin, cartToken),
      grantPageToken: pageToken(opts.pageTokenSecret, site.shopOrigin, linkGrant),
    });
  }

  function renderCheckout(
    site: SameOriginSite,
    req: Request,
    url: URL,
    form?: URLSearchParams,
  ): Promise<Response> {
    const cartToken = capabilityCookie(req, SAME_ORIGIN_CART_COOKIE);
    return renderPlatform(
      site,
      req,
      url,
      {
        cartToken,
        pageToken: pageToken(opts.pageTokenSecret, site.shopOrigin, cartToken),
        form,
      },
      accountOrigin(site) ?? undefined,
    );
  }

  async function renderPlatform(
    site: SameOriginSite,
    req: Request,
    url: URL,
    extra: Parameters<typeof render>[3],
    formOrigin?: string,
  ): Promise<Response> {
    const artifact = site.checkout_artifact ?? opts.checkoutArtifact;
    if (!artifact || !opts.pageTokenSecret)
      return text(503, "Checkout is not available yet", { "retry-after": "60" });
    const m = await manifest(artifact);
    if (m.kind !== "checkout") throw new Error(`artifact ${artifact} is not a checkout`);
    const r = await render(
      artifact,
      normalizeUrl(new URL(`${url.pathname}${url.search}`, site.shopOrigin)),
      site,
      extra,
    );
    const csp = contentSecurityPolicy("checkout", {
      scriptHashes: m.csp.script_hashes,
      styleHashes: m.csp.style_hashes,
      widgetOrigin,
      stripe: true,
      ...(formOrigin ? { formOrigin } : {}),
    });
    r.headers.set("content-security-policy", csp);
    return new Response(req.method === "HEAD" ? null : r.body, {
      status: r.status,
      headers: r.headers,
    });
  }

  // --- origins -------------------------------------------------------------------------------

  function legacyAccountRedirect(site: Site, url: URL): Response | null {
    const page = ACCOUNT_PAGE_RE.exec(url.pathname)?.[0];
    if (!page) return null;
    const target = accountOrigin(site);
    if (!target) return text(404, "Not found");
    return new Response(null, {
      status: 308,
      headers: { location: `${target}${page}${url.search}`, "cache-control": "no-store" },
    });
  }

  async function media(site: Site, p: string): Promise<Response> {
    // The public bucket is shared; a shop serves only its own tenant's images.
    if (!p.startsWith(`/media/${site.tenant_id}/`) || p.includes(".."))
      return text(404, "Not found");
    const res = await upstream(new Request(`${opts.mediaOrigin}${p}`));
    const headers = new Headers();
    for (const k of ["content-type", "cache-control", "etag", "last-modified"]) {
      const v = res.headers.get(k);
      if (v) headers.set(k, v);
    }
    headers.set("x-content-type-options", "nosniff");
    return new Response(res.body, { status: res.status, headers });
  }

  async function shop(
    site: Site,
    req: Request,
    url: URL,
    host: string,
    port: string,
    clientIp: string | undefined,
  ): Promise<Response> {
    const p = url.pathname;
    const legacy = legacyAccountRedirect(site, url);
    if (legacy) return legacy;
    if (site.closed && !site.preview) {
      const split = splitLocale(site, p);
      const path = split?.path ?? p;
      const asked = isPlatformPagePath(p) ? inCheckoutLanguage(site, req, url) : site;
      if (!staysOpen(site.closed, path))
        return closedResponse(site, site.closed, req, path, split?.locale ?? asked.locale);
    }
    const sameOrigin = sameOriginShop(site);
    if (sameOrigin) {
      const localized = inCheckoutLanguage(site, req, url);
      if (isPlatformPagePath(p) || p.startsWith("/_p/fake-pay/") || p === ORDER_AGAIN_PAGE)
        return platformPage(localized, req, url);
      if (p.startsWith("/_p/orders/"))
        return sameOriginOrderApi(
          localized,
          req,
          p.slice("/_p/orders".length),
          host,
          port,
          clientIp,
        );
      if (p === "/_p/withdraw" || p.startsWith("/_p/withdraw/"))
        return sameOriginWithdrawApi(
          localized,
          req,
          p.slice("/_p/withdraw".length),
          host,
          port,
          clientIp,
        );
      if (p.startsWith(ONE_CLICK_PREFIX))
        return oneClickUnsubscribe(site, req, p.slice(ONE_CLICK_PREFIX.length));
      if (p.startsWith("/_checkout/")) return checkoutAsset(site, req, p);
      if (p === "/_p/tokens.css") return tokensCss(site, req);
      if (p === "/_p/checkout" || (p.startsWith("/_p/checkout/") && p !== "/_p/checkout/start"))
        return sameOriginCheckoutApi(
          localized,
          req,
          p.slice("/_p/checkout".length),
          host,
          port,
          clientIp,
        );
    }
    const moved = await mainDomainRedirect(site, req.method, url, (h) => resolver.resolve(h));
    if (moved) return moved;
    if (p === "/_p/consent") return consentProxy(site, req, host, port, clientIp);
    // `/<locale>/…` of a non-default market locale (spec §9.1): theme pages and island reads
    // render in that locale from the unprefixed path. The locale is part of the cache key; the
    // cart keeps its unprefixed routes (cookie `Path=/_p`).
    const split = splitLocale(site, p);
    if (split) {
      const localized = { ...site, locale: split.locale };
      const inner = new URL(url);
      inner.pathname = split.path;
      // The product page's watch form posts under the page's locale prefix, so the
      // confirmation mail is written in the language the shopper read.
      if (split.path === "/_p/watch") return watchSubscribe(localized, req, host, port);
      if (split.path.startsWith("/_p/public/"))
        return publicProxy(localized, req, inner, split.path.slice("/_p/public".length));
      if (split.path === "/_p/mcp") return mcp(localized, req, host, port);
      if (!split.path.startsWith("/_") && !split.path.startsWith("/media/"))
        return renderTheme(localized, inner, req, port, `/${split.locale}`);
      return text(404, "Not found");
    }
    if (p === "/_p/cart" || p.startsWith("/_p/cart/"))
      return cartProxy(site, req, p.slice("/_p/cart".length), host, port);
    if (site.preview) {
      // Previews never hand a cart to the real checkout, count page views or collect events.
      if (p === "/_p/checkout/start")
        return new Response(PREVIEW_NOTICE, {
          headers: {
            "content-type": "text/html; charset=utf-8",
            "content-security-policy": "default-src 'none'; frame-ancestors 'self'",
          },
        });
      if (p === "/_p/e" || p === "/_p/newsletter") return new Response(null, { status: 204 });
      if (p === LOOK_PREVIEW_PATH && opts.adminOrigin)
        return new Response(lookPreviewScript(opts.adminOrigin), {
          headers: {
            "content-type": "text/javascript; charset=utf-8",
            "x-content-type-options": "nosniff",
          },
        });
    }
    if (p === "/_p/checkout/start")
      return sameOrigin
        ? sameOriginStart(inLanguageOfPage(site, req, url), req)
        : checkoutStart(inLanguageOfPage(site, req, url), req, host, port);
    if (p.startsWith("/_p/public/"))
      return publicProxy(site, req, url, p.slice("/_p/public".length));
    if (p === "/_p/recommendations") return recommendationsProxy(site, req, url);
    if (p === "/_p/e") return events(site, req, host, port);
    if (p === "/_p/newsletter") return newsletter(site, req, host, port);
    if (p === "/_p/watch") return watchSubscribe(site, req, host, port);
    if (p === "/_p/mcp") return mcp(site, req, host, port);
    if (p === "/_p/speculation-rules.json") {
      return new Response(SPECULATION_RULES, {
        headers: {
          "content-type": "application/speculationrules+json",
          "cache-control": "public, max-age=3600",
        },
      });
    }
    if (p.startsWith("/_p/") || p.startsWith("/_edge/"))
      return problem(404, "not_found", "unknown platform route");
    if (isPlatformPath(p)) return text(404, "Not found");
    if (req.method !== "GET" && req.method !== "HEAD")
      return text(405, "Method not allowed", { allow: "GET, HEAD" });
    if (p.startsWith("/media/")) return media(site, p);
    if (/^\/(robots\.txt|llms\.txt|sitemap[a-z0-9_-]*\.xml|feeds\/.+)$/.test(p)) {
      const res = await upstream(
        new Request(`${opts.apiOrigin}/storefront/v1/files${p}`, { headers: apiHeaders(site) }),
      );
      return new Response(res.body, {
        status: res.status,
        headers: {
          "content-type": res.headers.get("content-type") ?? "text/plain",
          "cache-control": "public, max-age=300",
        },
      });
    }
    const active = site.theme_artifact ? [site.theme_artifact] : [];
    const tested = site.experiment?.theme_arm;
    const arm = tested?.look_test ? undefined : tested?.artifact;
    if (p.startsWith("/_astro/")) {
      return (
        (await serveAsset(
          [...active, ...(arm ? [arm] : []), ...site.retained_artifacts],
          p,
          true,
        )) ?? text(404, "Not found")
      );
    }
    const assignment = arm ? await enrolment(site, req.headers) : undefined;
    const visitorArtifact = themeArm(site, assignment)?.artifact ?? site.theme_artifact;
    const pub = visitorArtifact ? await serveAsset([visitorArtifact], p, false) : null;
    if (!pub) return renderTheme(site, url, req, port);
    if (arm) pub.headers.set("cache-control", "private, no-cache");
    return pub;
  }

  function legacyCheckout(
    site: SameOriginSite,
    req: Request,
    url: URL,
    host: string,
    port: string,
  ): Response | Promise<Response> {
    const p = url.pathname;
    if (req.method === "POST" && p === "/_p/newsletter/unsubscribe")
      return newsletterLinks(site, req, url, "unsubscribe", host, port);
    if (req.method === "POST" && p === "/_p/flows/unsubscribe")
      return flowLink(site, req, url, host, port);
    const to = ORDER_PAGE_RE.test(p) ? p : LEGACY_CHECKOUT_PAGES.get(p);
    if (!to || (req.method !== "GET" && req.method !== "HEAD")) return text(404, "Not found");
    return new Response(null, {
      status: 308,
      headers: {
        location: `${site.shopOrigin}${to}${url.search}`,
        "cache-control": "no-store",
        "referrer-policy": "no-referrer",
      },
    });
  }

  async function checkout(
    market: Site,
    req: Request,
    url: URL,
    host: string,
    port: string,
    clientIp: string | undefined,
  ): Promise<Response> {
    const p = url.pathname;
    const legacy = legacyAccountRedirect(market, url);
    if (legacy) return legacy;
    if (market.closed && !staysOpen(market.closed, p)) {
      const { locale } = inCheckoutLanguage(market, req, url);
      return closedResponse(market, market.closed, req, p, locale);
    }
    if (sameOriginShop(market)) return legacyCheckout(market, req, url, host, port);
    const site = inCheckoutLanguage(market, req, url);
    const cartCookie = capabilityCookie(req, CHECKOUT_CART_COOKIE);
    const cart: Record<string, string> = cartCookie ? { "x-cart-token": cartCookie } : {};
    if (p === "/_p/withdraw" || p.startsWith("/_p/withdraw/")) {
      const rest = p.slice("/_p/withdraw".length);
      return checkoutProxy(
        site,
        req,
        "/withdrawals",
        rest,
        WITHDRAW_OPS,
        host,
        port,
        clientIp,
        cart,
      );
    }
    if (p === "/_p/checkout" || p.startsWith("/_p/checkout/")) {
      const rest = p.slice("/_p/checkout".length);
      return checkoutProxy(site, req, "/checkout", rest, CHECKOUT_OPS, host, port, clientIp, cart);
    }
    if (p.startsWith("/_p/orders/")) {
      const rest = p.slice("/_p/orders".length);
      return checkoutProxy(site, req, "/orders", rest, ORDER_OPS, host, port, clientIp, cart);
    }
    if (p.startsWith("/_p/fake-pay/"))
      return fakePay(site, req, url, p.slice("/_p/fake-pay/".length), { host, port });
    if (p === "/_p/consent") return consentProxy(site, req, host, port, clientIp);
    if (p === "/_p/reviews") return reviewSubmit(site, req, host, port);
    if (
      p === "/_p/flows/restore-cart" ||
      p === ORDER_AGAIN_PAGE ||
      p === "/_p/watch/confirm" ||
      p === "/watch/unsubscribe" ||
      p === "/flows/unsubscribe" ||
      p === "/_p/flows/unsubscribe"
    )
      return flowLink(site, req, url, host, port);
    const nl = /^\/_p\/newsletter\/(confirm|unsubscribe|resubscribe|click)$/.exec(p);
    if (nl?.[1]) return newsletterLinks(site, req, url, nl[1], host, port);
    if (p === "/start") {
      const h = url.searchParams.get("h") ?? "";
      // Only the browser that got the shop's 303 holds the matching handoff cookie. A link
      // planted by another site or pasted from mail is refused without burning the token, so an
      // attacker cannot push their cart into a victim's checkout.
      const digest = TOKEN_RE.test(h) ? handoffDigest(h) : undefined;
      const cookie = digest && readCookie(req.headers, handoffCookieName(digest));
      const redeemable =
        req.method === "GET" &&
        digest !== undefined &&
        cookie?.length === digest.length &&
        timingSafeEqual(Buffer.from(cookie), Buffer.from(digest));
      // Only this handoff's cookie is ever cleared: another tab's pending handoff stays intact.
      const clearBinding = digest && cookie ? handoffCookie(site.shop_host, digest, "", 0) : null;
      let cartToken: string | undefined;
      if (redeemable) {
        // Bound to this tenant and market by the API: another shop's checkout cannot redeem it.
        const res = await upstream(
          new Request(`${opts.apiOrigin}/storefront/v1/checkout/handoff`, {
            method: "POST",
            headers: apiHeaders(site, { "content-type": "application/json" }),
            body: JSON.stringify({ token: h }),
          }),
        );
        const got = res.ok ? ((await res.json()) as { cart_token?: unknown }).cart_token : null;
        if (typeof got === "string" && TOKEN_RE.test(got)) cartToken = got;
      }
      if (!cartToken) {
        return new Response(
          `<!doctype html><meta charset="utf-8"><title>Odkaz vypršel</title><p>Odkaz na pokladnu vypršel nebo už byl použit. <a href="${scheme}://${site.shop_host}${port}/">Zpět do obchodu</a></p>`,
          {
            status: 400,
            headers: {
              "content-type": "text/html; charset=utf-8",
              "cache-control": "no-store",
              "referrer-policy": "no-referrer",
              ...(clearBinding ? { "set-cookie": clearBinding } : {}),
            },
          },
        );
      }
      const headers = new Headers({
        location: "/",
        "cache-control": "no-store",
        "referrer-policy": "no-referrer",
      });
      headers.append(
        "set-cookie",
        `${CHECKOUT_CART_COOKIE}=${cartToken}; Path=/; HttpOnly; Secure; SameSite=Lax`,
      );
      if (clearBinding) headers.append("set-cookie", clearBinding);
      rememberLanguage(site, headers);
      return new Response(null, { status: 303, headers });
    }
    if (p === "/_p/tokens.css") return tokensCss(site, req);
    if (p.startsWith("/_p/") || p.startsWith("/_edge/"))
      return problem(404, "not_found", "unknown platform route");
    if (isSameOriginCheckoutPath(p) || platformSegment(p) === "account")
      return text(404, "Not found");
    if (req.method !== "GET" && req.method !== "HEAD")
      return text(405, "Method not allowed", { allow: "GET, HEAD" });
    if (p.startsWith("/media/")) return media(site, p);
    const checkoutArtifact = site.checkout_artifact ?? opts.checkoutArtifact;
    if (!checkoutArtifact)
      return text(503, "Checkout is not available yet", { "retry-after": "60" });
    const asset = await serveAsset([checkoutArtifact], p, p.startsWith("/_checkout/"));
    if (asset) return asset;

    const m = await manifest(checkoutArtifact);
    if (req.method === "GET") opts.counters?.page(site, "checkout");
    if (m.kind !== "checkout") throw new Error(`artifact ${checkoutArtifact} is not a checkout`);
    const consentSubject = readCookie(req.headers, CONSENT_ID_COOKIE);
    const r = await render(checkoutArtifact, normalizeUrl(url), site, {
      cartToken: cartCookie,
      consentSubject:
        consentSubject && CONSENT_ID_RE.test(consentSubject) ? consentSubject : undefined,
    });
    const headers = r.headers;
    const csp = contentSecurityPolicy("checkout", {
      scriptHashes: m.csp.script_hashes,
      styleHashes: m.csp.style_hashes,
      widgetOrigin,
      // Stripe.js only where a payment can happen: the checkout and the order page.
      stripe: url.pathname === "/" || ORDER_PAGE_RE.test(url.pathname),
    });
    const pays = r.status === 200 && ORDER_PAGE_RE.test(url.pathname);
    for (const [k, v] of Object.entries(securityHeaders("checkout", csp, pays))) headers.set(k, v);
    headers.set("cache-control", "no-store");
    // Newsletter pages (WP18) post their forms to this origin: `same-origin` keeps the token
    // from other sites while the browser still sends a real Origin (not `null`) with the form.
    // So does the review form (WP16).
    if (
      url.pathname === "/newsletter" ||
      url.pathname.startsWith("/newsletter/") ||
      url.pathname === "/review" ||
      url.pathname === "/watch/confirm" ||
      url.pathname === "/restore-cart" ||
      url.pathname === "/order-again"
    )
      headers.set("referrer-policy", "same-origin");
    else if (
      url.searchParams.has("token") ||
      url.searchParams.has("t") ||
      url.pathname === "/withdraw" ||
      (url.pathname.startsWith("/o/") && !pays)
    )
      headers.set("referrer-policy", "no-referrer");
    else if (pays) headers.set("referrer-policy", PLATFORM_REFERRER_POLICY);
    if (url.searchParams.has(LANGUAGE_PARAM)) rememberLanguage(site, headers);
    return new Response(req.method === "HEAD" ? null : r.body, { status: r.status, headers });
  }

  async function accountCode(
    site: Site,
    req: Request,
    url: URL,
    purpose: "identify" | "placement",
  ) {
    if (req.method !== "GET") return text(405, "Method not allowed", { allow: "GET" });
    const state = url.searchParams.get("state") ?? "";
    const origin = url.searchParams.get("origin") ?? "";
    const session = capabilityCookie(req, SESSION_COOKIE);
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/customer/account-codes`, {
        method: "POST",
        headers: apiHeaders(site, {
          "content-type": "application/json",
          ...(session ? { "x-customer-session": session } : {}),
        }),
        body: JSON.stringify({ purpose, state, origin }),
      }),
    );
    const seeOther = (location: string) =>
      new Response(null, {
        status: 303,
        headers: { location, "cache-control": "no-store", "referrer-policy": "no-referrer" },
      });
    if (res.status === 401 && purpose === "identify") {
      const next = `${url.pathname}?${new URLSearchParams({ state, origin })}`;
      return seeOther(`/account?${new URLSearchParams({ next })}`);
    }
    if (res.status === 400) return text(400, "Bad request");
    if (res.status !== 201) return text(502, "Bad gateway");
    const { code } = (await res.json()) as { code: string };
    return seeOther(`${origin}/checkout/${purpose}?${new URLSearchParams({ state, code })}`);
  }

  async function googleReturn(site: Site, req: Request, url: URL, clientIp: string | undefined) {
    if (req.method !== "GET") return text(405, "Method not allowed", { allow: "GET" });
    const [code, ...more] = url.searchParams.getAll("code");
    const browser = capabilityCookie(req, GOOGLE_COOKIE);
    const res = await upstream(
      new Request(`${opts.apiOrigin}/storefront/v1/customer/google/finish`, {
        method: "POST",
        headers: apiHeaders(site, {
          "content-type": "application/json",
          ...(browser ? { "x-google-browser": browser } : {}),
          ...(clientIp ? { "x-client-ip": clientIp } : {}),
        }),
        body: JSON.stringify(code && !more.length && TOKEN_RE.test(code) ? { code } : {}),
      }),
    );
    const said = res.ok ? ((await res.json()) as { outcome: string; redirect: string }) : null;
    const redirect = said && /^\/(?![/\\])/.test(said.redirect) ? said.redirect : "/account";
    const minted = res.headers.get("x-session-token");
    const headers = new Headers({ "cache-control": "no-store", "referrer-policy": "no-referrer" });
    if (said?.outcome === "signed_in" && minted && TOKEN_RE.test(minted)) {
      headers.append("set-cookie", sessionCookie(minted));
      headers.set("location", redirect);
    } else {
      const google = said && said.outcome !== "signed_in" ? said.outcome : "failed";
      const query = new URLSearchParams({ google });
      if (redirect !== "/account") query.set("next", redirect);
      headers.set("location", `/account?${query}`);
    }
    return new Response(null, { status: 303, headers });
  }

  async function account(
    site: Site,
    req: Request,
    url: URL,
    host: string,
    port: string,
    clientIp: string | undefined,
  ): Promise<Response> {
    const p = url.pathname;
    if (p.startsWith("/_p/account/"))
      return accountProxy(site, req, p.slice("/_p/account".length), host, port, clientIp);
    if (p === "/_p/tokens.css") return tokensCss(site, req);
    if (p.startsWith("/_checkout/")) return checkoutAsset(site, req, p);
    if (p === "/")
      return new Response(null, {
        status: 303,
        headers: { location: "/account", "cache-control": "no-store" },
      });
    if (p === "/identify" || p === "/placement")
      return accountCode(site, req, url, p === "/identify" ? "identify" : "placement");
    if (p === GOOGLE_RETURN) return googleReturn(site, req, url, clientIp);
    if (!ACCOUNT_PAGE_RE.test(p)) return text(404, "Not found");
    if (req.method !== "GET" && req.method !== "HEAD")
      return text(405, "Method not allowed", { allow: "GET, HEAD" });
    const checkoutArtifact = site.checkout_artifact ?? opts.checkoutArtifact;
    if (!checkoutArtifact)
      return text(503, "Accounts are not available yet", { "retry-after": "60" });
    const m = await manifest(checkoutArtifact);
    if (m.kind !== "checkout") throw new Error(`artifact ${checkoutArtifact} is not a checkout`);
    const r = await render(checkoutArtifact, normalizeUrl(url), site, {
      sessionToken: capabilityCookie(req, SESSION_COOKIE),
    });
    const headers = r.headers;
    const csp = contentSecurityPolicy("account", {
      scriptHashes: m.csp.script_hashes,
      styleHashes: m.csp.style_hashes,
    });
    for (const [k, v] of Object.entries(securityHeaders("account", csp))) headers.set(k, v);
    headers.set("cache-control", "no-store");
    headers.set("x-frame-options", "DENY");
    headers.set(
      "referrer-policy",
      p === "/account/verify" ? "no-referrer" : PLATFORM_REFERRER_POLICY,
    );
    return new Response(req.method === "HEAD" ? null : r.body, { status: r.status, headers });
  }

  async function handle(request: Request): Promise<Response> {
    if (request.headers.get("service-worker") === "script")
      return new Response(null, { status: 403, headers: { "cache-control": "no-store" } });
    const url = new URL(request.url);
    const rawHost = request.headers.get("host") ?? url.host;
    const host = normalizeHost(rawHost);
    if (!host) return text(400, "Bad host");
    const port = /:\d{1,5}$/.exec(rawHost)?.[0] ?? "";
    // Caddy appends the peer address to X-Forwarded-For; only that last entry is trustworthy.
    // It feeds rate limits and salted hashes (never stored raw) and is stripped with the rest.
    const lastHop = request.headers.get("x-forwarded-for")?.split(",").at(-1)?.trim();
    const clientIp =
      signedRateIp(request.headers.get("x-e2e-rate-key"), opts.e2eRateSecret) ??
      (lastHop && IP_RE.test(lastHop) ? lastHop : undefined);
    const req = new Request(request, { headers: stripUntrusted(request.headers) });
    // Canonical URL the worker sees: public scheme + the validated host.
    const publicUrl = new URL(`${scheme}://${host}${port}${url.pathname}${url.search}`);

    if (host.startsWith("preview-")) return preview(request, req, publicUrl, host, port, clientIp);
    const origin = classifyHost(host);
    const resolved = await resolver.resolve(origin.shopHost);
    if (!resolved) return text(404, "Unknown shop");
    // Local dev also serves the shops over TLS; Caddy sets X-Forwarded-Proto and drops client
    // values.
    const requestScheme =
      scheme === "http" && request.headers.get("x-forwarded-proto") === "https" ? "https" : scheme;
    if (resolved.kind === "account") {
      if (origin.kind !== "shop") return text(404, "Unknown shop");
      const site: Site = {
        ...resolved,
        clientIp,
        shopOrigin: new URL(`${requestScheme}://${resolved.shop_host}${port}`).origin,
      };
      return account(site, req, publicUrl, host, port, clientIp);
    }
    // A per-request copy: the resolver's cached object is shared between requests.
    const site: Site = {
      ...resolved,
      clientIp,
      shopOrigin: new URL(`${requestScheme}://${origin.shopHost}${port}`).origin,
    };
    return origin.kind === "shop"
      ? shop(site, req, publicUrl, host, port, clientIp)
      : checkout(site, req, publicUrl, host, port, clientIp);
  }

  /**
   * `preview-<n>--<shop>` (WP23, A21). The admin's link carries `?preview_token=`; the edge has
   * the API verify it (tenant + revision + expiry, HMAC), swaps it for a host-only partitioned
   * cookie (the preview lives in the admin's iframe) and redirects to the clean URL. Every
   * response is `no-store` + `noindex`; theme pages may be framed by the admin origin only.
   */
  async function preview(
    raw: Request,
    req: Request,
    url: URL,
    host: string,
    port: string,
    clientIp: string | undefined,
  ): Promise<Response> {
    const denied = (why: string) =>
      text(401, `${why} Open the preview again from the admin.`, {
        "x-robots-tag": "noindex, nofollow",
        "referrer-policy": "no-referrer",
      });
    if (!opts.previews || !PREVIEW_HOST_RE.test(host)) return text(404, "Unknown preview");
    const fromLink = url.searchParams.get("preview_token");
    const token = fromLink ?? readCookie(raw.headers, PREVIEW_COOKIE);
    if (!token || !PREVIEW_TOKEN_RE.test(token))
      return denied("This preview link is missing or invalid.");
    const resolved = await opts.previews.resolve(host, token);
    if (!resolved?.preview)
      return denied("This preview link has expired or is not valid for this revision.");
    if (fromLink !== null) {
      const clean = new URL(url);
      clean.searchParams.delete("preview_token");
      const maxAge = Math.max(0, Math.floor((resolved.preview.expiresAt - Date.now()) / 1000));
      return new Response(null, {
        status: 303,
        headers: {
          location: `/${clean.pathname.replace(/^[/\\]+/, "")}${clean.search}`,
          "set-cookie": `${PREVIEW_COOKIE}=${token}; Path=/; HttpOnly; Secure; SameSite=None; Partitioned; Max-Age=${maxAge}`,
          "cache-control": "no-store",
          "referrer-policy": "no-referrer",
          "x-robots-tag": "noindex, nofollow",
        },
      });
    }
    const site: Site = { ...resolved, clientIp };
    const res = await shop(site, req, url, host, port, clientIp);
    const headers = new Headers(res.headers);
    headers.set("cache-control", "no-store");
    headers.set("x-robots-tag", "noindex, nofollow");
    headers.set("x-preview-revision", String(resolved.preview.revision));
    return new Response(res.body, { status: res.status, statusText: res.statusText, headers });
  }

  function unavailable(err: unknown, requestUrl: string): Response {
    // An upstream error may quote its request URL or a theme-controlled token.
    log({
      level: "error",
      msg: "request failed",
      path: safePath(requestUrl),
      error: err instanceof TimeoutError ? "timeout" : "upstream",
    });
    return text(err instanceof TimeoutError ? 504 : 502, "Shop temporarily unavailable");
  }

  async function fetchHandler(request: Request): Promise<Response> {
    const response = await handle(request).catch((err: unknown) => unavailable(err, request.url));
    // Even rejected requests and render failures must not leak a withdrawal capability.
    const path = new URL(request.url).pathname;
    if (path === "/withdraw" || path === "/_p/withdraw" || path.startsWith("/_p/withdraw/")) {
      if (response.headers.get("referrer-policy") !== PLATFORM_REFERRER_POLICY)
        response.headers.set("referrer-policy", "no-referrer");
      response.headers.set("cache-control", "no-store");
    }
    return response;
  }

  /** Internal admin surface (separate port, never routed by Caddy). */
  async function admin(request: Request): Promise<Response> {
    const url = new URL(request.url);
    if (url.pathname === "/_edge/healthz")
      return Response.json({ status: "ok", workers: pool.size });
    if (url.pathname !== "/_edge/purge" || request.method !== "POST") return text(404, "Not found");
    if (!bearerMatches(request.headers.get("authorization"), opts.purgeToken))
      return text(401, "Unauthorized");
    const body = (await request.json().catch(() => null)) as {
      tenant_id?: unknown;
      tags?: unknown;
      all?: unknown;
    } | null;
    const tenantId = typeof body?.tenant_id === "string" ? body.tenant_id : undefined;
    const tags = Array.isArray(body?.tags)
      ? body.tags.filter((t): t is string => typeof t === "string")
      : undefined;
    const all = body?.all === true;
    if (!tenantId && !tags && !all)
      return problem(400, "bad_request", "tenant_id, tags or all required");
    resolver.purge(all ? undefined : tenantId);
    opts.previews?.purge(all ? undefined : tenantId);
    const purged = cache.purge({ tenantId, tags, all });
    log({ level: "info", msg: "purge", tenant: tenantId, tags: tags?.length ?? 0, all, purged });
    return Response.json({ purged });
  }

  /**
   * Artifact GC for the local cache (follow-up WP2): removes unpacked artifacts nobody needed
   * for `maxAgeMs` and that no worker runs. They are downloaded (and verified) again on demand.
   */
  async function pruneArtifacts(maxAgeMs: number, now = Date.now()): Promise<string[]> {
    const removed: string[] = [];
    for (const e of await readdir(opts.artifactRoot, { withFileTypes: true }).catch(() => [])) {
      if (!e.isDirectory() || !/^[0-9a-f]{32}$/.test(e.name)) continue;
      const id = e.name;
      const dir = path.join(opts.artifactRoot, id);
      const mtime = (await stat(dir).catch(() => null))?.mtimeMs ?? now;
      // Decided synchronously, after the last await: no request can start using the
      // artifact between this check and marking it as being pruned.
      if (pool.ids().has(id) || now - (used.get(id) ?? mtime) < maxAgeMs) continue;
      let done: () => void = () => {};
      pruning.set(id, new Promise<void>((r) => (done = r)));
      manifests.delete(id);
      used.delete(id);
      try {
        // Renamed away first: a concurrent download starts from a clean slate.
        const trash = path.join(opts.artifactRoot, `.prune-${id}-${Date.now()}`);
        await rename(dir, trash);
        await rm(trash, { recursive: true, force: true });
        removed.push(id);
      } finally {
        pruning.delete(id);
        done();
      }
    }
    return removed;
  }

  return {
    fetch: fetchHandler,
    admin,
    pool,
    pruneArtifacts,
    cache,
    registry,
    get outboundDenied() {
      return outboundDenied;
    },
    async dispose() {
      await pool.dispose();
    },
  };
}

export type Gateway = ReturnType<typeof createGateway>;

function bearerMatches(header: string | null, expected: string) {
  const got = Buffer.from(header?.replace(/^Bearer /, "") ?? "");
  const want = Buffer.from(expected);
  return expected.length >= 16 && got.length === want.length && timingSafeEqual(got, want);
}

class TimeoutError extends Error {}

const MAX_RENDER_BYTES = 5 * 1024 * 1024;

interface Look {
  css: string;
  style: string;
  cspSource: string;
}

const sha256 = (s: string) => createHash("sha256").update(s).digest("base64");

function styleOf(css: string): Look {
  const beatsThemeRoot = `:root${css.trim()}`;
  return {
    css,
    style: `<style>${beatsThemeRoot}</style>`,
    cspSource: `sha256-${sha256(beatsThemeRoot)}`,
  };
}

function inHead(body: Uint8Array<ArrayBuffer>, added: string): Uint8Array<ArrayBuffer> {
  const html = Buffer.from(body.buffer, body.byteOffset, body.byteLength);
  const at = html.indexOf("</head>");
  return at < 0
    ? body
    : Buffer.concat([html.subarray(0, at), Buffer.from(added), html.subarray(at)]);
}

const ASSET_CSP =
  "default-src 'none'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; font-src 'self'; sandbox";

/** Reads a body stream, cancelling it as soon as it exceeds `max` bytes (then rejects). */
async function readCapped(
  stream: ReadableStream<Uint8Array> | null,
  max: number,
  signal?: AbortSignal,
): Promise<Uint8Array<ArrayBuffer>> {
  const out = new Uint8Array(new ArrayBuffer(0));
  if (!stream) return out;
  const chunks: Uint8Array[] = [];
  let total = 0;
  const reader = stream.getReader();
  const cancel = () => void reader.cancel().catch(() => {});
  signal?.addEventListener("abort", cancel, { once: true });
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > max) {
        await reader.cancel();
        throw new Error(`body over ${max} bytes`);
      }
      chunks.push(value);
    }
  } finally {
    signal?.removeEventListener("abort", cancel);
    reader.releaseLock();
  }
  const body = new Uint8Array(new ArrayBuffer(total));
  let offset = 0;
  for (const c of chunks) {
    body.set(c, offset);
    offset += c.byteLength;
  }
  return body;
}

function withTimeout<T>(p: Promise<T>, ms: number, onTimeout?: () => void): Promise<T> {
  let timer: NodeJS.Timeout | undefined;
  return Promise.race([
    p,
    new Promise<never>((_, reject) => {
      timer = setTimeout(() => {
        onTimeout?.();
        reject(new TimeoutError(`timed out after ${ms} ms`));
      }, ms);
    }),
  ]).finally(() => clearTimeout(timer));
}

/** The anonymous consent subject from its cookie, as an API header (A20). */
/**
 * The consent subject (A20) and, with it, the browser's user agent: Meta requires it on
 * website events, and the API keeps it only while an `ads`-consented delivery is open (WP20).
 * Nothing without a consent cookie.
 */
function consentSubject(req: Request): Record<string, string> {
  const subject = readCookie(req.headers, CONSENT_ID_COOKIE);
  if (!subject || !CONSENT_ID_RE.test(subject)) return {};
  const ua = (req.headers.get("user-agent") ?? "").replace(/[^\x20-\x7e]/g, "").slice(0, 512);
  return { "x-consent-subject": subject, ...(ua ? { "x-client-user-agent": ua } : {}) };
}

async function refusalCode(res: Response): Promise<string> {
  const code = ((await res.json().catch(() => null)) as { code?: unknown } | null)?.code;
  return typeof code === "string" && /^[a-z_]{1,40}$/.test(code) ? code : "failed";
}

/** API answers keep a rate limit's `Retry-After` (spec §8.1) when proxied. */
function withRetryAfter(res: Response, init: HeadersInit): Headers {
  const headers = new Headers(init);
  const retry = res.headers.get("retry-after");
  if (res.status === 429 && retry && /^\d{1,5}$/.test(retry)) headers.set("retry-after", retry);
  return headers;
}

function safeHost(url: string) {
  try {
    return new URL(url).host;
  } catch {
    return "invalid";
  }
}

function safePath(url: string) {
  try {
    const path = new URL(url).pathname;
    const capability = /^(\/(?:_p\/)?(?:withdraw|orders|o))(?:\/|$)/.exec(path);
    if (capability) return `${capability[1]}/[redacted]`;
    // Unknown paths may themselves contain a capability, so do not echo them.
    if (!/^\/(?:_p\/public|_astro|p|c|pages|blog|search)(?:\/|$)/.test(path)) return "<unmatched>";
    return path;
  } catch {
    return "invalid";
  }
}
