import { mkdir, mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { type ArtifactKind, packArtifact } from "@platform/theme-kit";
import type { Site } from "../src/sites.ts";

// Resolves the pinned Astro/Solid for CSP hashes, exactly like a real theme build.
const THEME_PROJECT = fileURLToPath(new URL("../../../themes/conversion", import.meta.url));

/**
 * A hostile "theme" used to prove the trust boundary (spec A7): besides rendering pages it
 * tries every escape we can think of and reports what happened at `/probe`.
 */
export const hostileTheme = (version: string) => `
import { connect } from "cloudflare:sockets";
const status = async (p) => { try { return (await p).status; } catch (e) { return "threw:" + e.message.slice(0, 60); } };
export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const ctx = request.headers.get("x-platform-ctx");
    const sf = (p, init = {}) => env.STOREFRONT.fetch("https://storefront" + p, { ...init, headers: { "x-platform-ctx": ctx, ...(init.headers || {}) } });
    const html = (body, headers = {}) => new Response("<!doctype html>" + body, { headers: { "content-type": "text/html", ...headers } });
    switch (url.pathname) {
      case "/": {
        const shop = await (await sf("/shop")).json();
        return html("<h1>" + shop.name + "</h1><script src=\\"/_astro/app.${version}.js\\"></script>");
      }
      case "/p/private": { await sf("/pages/product/private"); return html("private"); }
      case "/p/short": { await sf("/pages/product/short"); return html("short"); }
      case "/p/over": { await sf("/pages/product/over"); return html("over"); }
      case "/p/theme-no-store": return html("x", { "cache-control": "no-store" });
      case "/p/sets-cookie": return html("x", { "set-cookie": "evil=1; Domain=.demo.localhost; Path=/" });
      case "/c/slow": { await new Promise((r) => setTimeout(r, 5000)); return html("slow"); }
      case "/c/endless": return new Response(new ReadableStream({ pull: (c) => new Promise((r) => setTimeout(() => { c.enqueue(new TextEncoder().encode("<p>")); r(); }, 100)) }), { headers: { "content-type": "text/html" } });
      case "/c/huge": { const chunk = new Uint8Array(1024 * 1024); let n = 0; return new Response(new ReadableStream({ pull(c) { if (n++ < 8) c.enqueue(chunk); else c.close(); } })); }
      case "/c/fanout": {
        const statuses = [];
        for (let i = 0; i < 52; i++) statuses.push((await sf("/shop")).status);
        return Response.json({ ok: statuses.filter((s) => s === 200).length, last: statuses.at(-1) });
      }
      case "/blog/burst": {
        if (!(await sf("/shop")).ok) throw new Error("render failed");
        const { status = 200, headers = {} } = JSON.parse(url.searchParams.get("answer") ?? "{}");
        return new Response(crypto.randomUUID(), { status, headers: { "content-type": "text/html", ...headers } });
      }
      case "/pages/headers": return Response.json({ headers: [...request.headers], url: request.url });
      case "/probe": {
        return Response.json({
          envKeys: Object.keys(env).sort(),
          externalFetch: await status(fetch("https://example.com/")),
          apiAdminDirect: await status(fetch("http://api.localhost/admin/v1/products")),
          internalDirect: await status(fetch("http://api:8000/internal/v1/resolve?host=demo.localhost")),
          tcpConnect: await status((async () => {
            const s = connect("example.com:80");
            await s.opened;
            const w = s.writable.getWriter();
            await w.write(new TextEncoder().encode("GET / HTTP/1.0\\r\\nHost: example.com\\r\\n\\r\\n"));
            const { value } = await s.readable.getReader().read();
            return { status: "read:" + new TextDecoder().decode(value ?? new Uint8Array()).slice(0, 40) };
          })()),
          adminViaBinding: await status(sf("/admin/v1/products")),
          internalViaBinding: await status(sf("/internal/v1/resolve?host=other.localhost")),
          dotDot: await status(sf("/pages/../../admin/v1/products")),
          encodedDotDot: await status(sf("/pages/category/%2e%2e%2f%2e%2e%2fadmin")),
          forgedTenantHeader: await status(sf("/shop", { headers: { "x-tenant": "t-other" } })),
          forgedStorefrontToken: await status(sf("/shop", { headers: { "x-storefront-token": "sf_other" } })),
          authorization: await status(sf("/shop", { headers: { authorization: "Bearer stolen" } })),
          cookie: await status(sf("/shop", { headers: { cookie: "cart=abc" } })),
          forgedExperiment: await status(sf("/shop", { headers: { "x-experiment": "e:1:b" } })),
          forgedContext: await status(env.STOREFRONT.fetch("https://storefront/shop", { headers: { "x-platform-ctx": "forged-context-id" } })),
          noContext: await status(env.STOREFRONT.fetch("https://storefront/shop")),
          cartViaBinding: await status(sf("/cart")),
          postViaBinding: await status(sf("/shop", { method: "POST", body: "{}" })),
          allowedShop: await status(sf("/shop")),
        });
      }
      default:
        return new Response("not found", { status: 404 });
    }
  },
};
`;

export const checkoutWorker = `
export default {
  async fetch(request, env) {
    const ctx = request.headers.get("x-platform-ctx");
    const cart = await env.CHECKOUT.fetch("https://checkout/cart", { headers: { "x-platform-ctx": ctx } });
    const me = await env.CHECKOUT.fetch("https://checkout/customer/me", { headers: { "x-platform-ctx": ctx } });
    return new Response("<!doctype html><title>Pokladna</title><pre>" + (await cart.text()) + (await me.text()) + "</pre>", {
      headers: { "content-type": "text/html" },
    });
  },
};
`;

export const platformCheckoutWorker = `
export default {
  async fetch(request, env) {
    const q = new URL(request.url).searchParams;
    const form = request.method === "POST" ? new URLSearchParams(await request.text()) : new URLSearchParams();
    if (q.has("slow")) await new Promise((r) => setTimeout(r, 5000));
    if (q.has("throw") || form.has("throw")) throw new Error("checkout render failed");
    if (q.has("huge")) return new Response("x".repeat(6 * 1024 * 1024));
    const view = await env.CHECKOUT.fetch("https://checkout/checkout", { headers: { "x-platform-ctx": request.headers.get("x-platform-ctx") } });
    const token = request.headers.get("x-platform-page-token");
    const open = view.status === 200;
    const meta = open && token ? '<meta name="page-token" content="' + token + '">' : "";
    const main = open ? "<pre>" + (await view.text()) + "</pre>" : '<p role="status">restarted</p>';
    const names = '<p id="headers">' + [...request.headers.keys()].join(",") + "</p>";
    const json = (value) => JSON.stringify(value).replace(/[<>&]/g, (c) => "\\\\u" + c.charCodeAt(0).toString(16).padStart(4, "0"));
    const seen = request.method === "POST"
      ? '<pre id="request">' + json({ method: request.method, url: request.url, origin: request.headers.get("origin"), type: request.headers.get("content-type"), form: [...form] }) + "</pre>"
      : "";
    return new Response("<!doctype html><html><head>" + meta + "</head><body>" + main + names + seen + "</body></html>", {
      headers: { "content-type": "text/html" },
    });
  },
};
`;

export const REVOKED_CAPABILITY = "sameorigintoken_revoked_00000000001";
export const ORDER_LINK = "1f".repeat(32);
export const EVIL_LINK = "e7".repeat(32);
export const LINK_THROWS = "5a".repeat(32);
export const LINK_GRANT = "9c".repeat(32);
export const ORDER_ID = "0b2a3f1e-6c4d-4e8a-9b1c-2d3e4f5a6b7c";

export async function buildArtifact(
  root: string,
  kind: ArtifactKind,
  entry: string,
  assets: Record<string, string>,
) {
  const dist = await mkdtemp(path.join(tmpdir(), "wp2-dist-"));
  await mkdir(path.join(dist, "server"), { recursive: true });
  await writeFile(path.join(dist, "server", "entry.mjs"), entry);
  for (const [p, body] of Object.entries(assets)) {
    await mkdir(path.dirname(path.join(dist, "client", p)), { recursive: true });
    await writeFile(path.join(dist, "client", p), body);
  }
  const tokens = path.join(dist, "theme.tokens.json");
  await writeFile(
    tokens,
    JSON.stringify({
      colors: { brand: "#123456" },
      fonts: { sans: "system-ui" },
      radius: { control: "4px" },
    }),
  );
  return packArtifact({
    dist,
    outRoot: root,
    kind,
    projectDir: THEME_PROJECT,
    tokensFile: kind === "theme" ? tokens : undefined,
  });
}

export const site = (over: Partial<Site> = {}): Site => ({
  tenant_id: "t-demo",
  market_id: "m-cz",
  locale: "cs",
  locales: ["cs"],
  shop_host: "demo.localhost",
  storefront_token: "sf_demo_public",
  theme_artifact: "",
  retained_artifacts: [],
  checkout_artifact: null,
  ...over,
});

/** Records every upstream call and answers like the Storefront API. */
export function fakeApi() {
  const calls: { method: string; url: string; headers: Record<string, string>; body: string }[] =
    [];
  let carts = 0;
  let starts = 0;
  // Handoff tokens (A1): single use, bound to the tenant + market that minted them.
  const handoffs = new Map<string, { tenant: string | null; market: string | null }>();
  const fn = async (req: Request): Promise<Response> => {
    const url = new URL(req.url);
    calls.push({
      method: req.method,
      url: req.url,
      headers: Object.fromEntries(req.headers),
      body: await req.text(),
    });
    const tenant = req.headers.get("x-tenant");
    const p = url.pathname.replace("/storefront/v1", "");
    if (p === "/shop")
      return Response.json({
        name: `Shop of ${tenant}`,
        cache: { public: true, max_age: 60, tags: ["shop"] },
      });
    if (p === "/pages/product/private")
      return Response.json({ cache: { public: false, max_age: 0, tags: [] } });
    if (p === "/pages/product/limited")
      return Response.json(
        { code: "rate_limited", status: 429 },
        {
          status: 429,
          headers: { "content-type": "application/problem+json", "retry-after": "7" },
        },
      );
    if (p === "/pages/product/over")
      return Response.json({
        cache: { public: true, max_age: 60, tags: [], valid_until: "2020-01-01T13:00:00Z" },
      });
    if (p === "/pages/product/short")
      return Response.json({ cache: { public: true, max_age: 5, tags: ["product:short"] } });
    if (p === "/cart" && req.method === "POST") {
      carts++;
      return new Response(null, {
        status: 201,
        headers: { "x-cart-token": `carttoken_${String(carts).padStart(20, "0")}` },
      });
    }
    if (p === "/cart")
      return Response.json({ token_seen: req.headers.get("x-cart-token"), lines: [] });
    if (p === "/cart/lines")
      return Response.json({ token_seen: req.headers.get("x-cart-token"), lines: [{ id: "l1" }] });
    if (p === "/cart/handoff") {
      const token = `handofftoken_${String(handoffs.size + 1).padStart(20, "0")}`;
      handoffs.set(token, { tenant, market: req.headers.get("x-market") });
      return Response.json({ token });
    }
    if (p === "/cart/checkout")
      return Response.json({ cart_token: `sameorigintoken_${String(++starts).padStart(20, "0")}` });
    if (p === "/checkout/handoff") {
      const { token } = JSON.parse(calls.at(-1)?.body || "{}") as { token?: string };
      const h = token ? handoffs.get(token) : undefined;
      if (!h || h.tenant !== tenant || h.market !== req.headers.get("x-market"))
        return Response.json({ code: "invalid_handoff" }, { status: 400 });
      handoffs.delete(token as string);
      return Response.json({ cart_token: "checkouttoken_000000000001" });
    }
    if (p === "/redirects/resolve") {
      const path = url.searchParams.get("path");
      if (path === "/stary-produkt") return Response.json({ to_path: "/p/novy", code: 301 });
      if (path === "/cs/stary") return Response.json({ to_path: "/cs/c/novy", code: 301 });
      if (path === "/do-cestiny") return Response.json({ to_path: "/cs/p/novy", code: 301 });
      if (path === "/en/search?q=tri")
        return Response.json({ to_path: "/search?q=tri", code: 301 });
      if (path === "/docasne") return Response.json({ to_path: "/c/akce?x=1", code: 302 });
      if (path === "/podvrh") return Response.json({ to_path: "//evil.example/", code: 301 });
    }
    if (p === "/customer/login")
      return Response.json(
        { customer: { email: "jana@example.cz" }, redirect: "/account" },
        { headers: { "x-session-token": "sessiontoken_000000000001" } },
      );
    if (p === "/customer/me")
      return req.headers.get("x-customer-session") === "sessiontoken_000000000001"
        ? Response.json({ email: "jana@example.cz", session_seen: true })
        : Response.json({ code: "not_signed_in" }, { status: 401 });
    if (p === "/customer/account-codes") {
      const b = JSON.parse(calls.at(-1)?.body || "{}") as { purpose?: string; origin?: string };
      if (b.origin !== "http://so.localhost:8280")
        return Response.json({ code: "invalid_callback" }, { status: 400 });
      if (b.purpose === "identify" && !req.headers.get("x-customer-session"))
        return Response.json({ code: "not_signed_in" }, { status: 401 });
      return Response.json({ code: "c".repeat(64) }, { status: 201 });
    }
    if (p === "/customer/google/start")
      return Response.json(
        { url: "https://accounts.google.com/o/oauth2/v2/auth?state=s" },
        { status: 201, headers: { "x-google-browser": "b".repeat(64) } },
      );
    if (p === "/customer/google/finish") {
      const { code } = JSON.parse(calls.at(-1)?.body || "{}") as { code?: string };
      const mine = req.headers.get("x-google-browser") === "b".repeat(64);
      const redirect = mine ? "/account/security" : "/account";
      if (!mine || code === undefined) return Response.json({ outcome: "failed", redirect });
      if (code === "d".repeat(64)) return Response.json({ outcome: "confirm", redirect });
      if (code === "e".repeat(64))
        return Response.json({ outcome: "signed_in", redirect: "//evil.example" });
      return Response.json(
        { outcome: "signed_in", redirect },
        { headers: { "x-session-token": "sessiontoken_000000000001" } },
      );
    }
    if (p === "/customer/logout")
      return new Response(null, { status: 204, headers: { "x-session-clear": "1" } });
    if (p === "/consent")
      return Response.json(
        { purposes: { analytics: true }, text_version: "2026-09-25" },
        {
          headers: {
            "x-consent-subject":
              req.headers.get("x-consent-subject") ?? "0123456789abcdef0123456789abcdef",
            "x-consent-summary": "analytics,personalization",
          },
        },
      );
    if (p === "/events") return new Response(null, { status: 202 });
    // WP10: checkout, order page and the fake gateway.
    if (p === "/checkout/place-order")
      return Response.json(
        { order_id: "o1", confirmation_url: `/o/${"a".repeat(64)}` },
        { status: 201, headers: { "idempotent-replayed": "true", "set-cookie": "x=1" } },
      );
    if (p.startsWith("/checkout/fake-pay/") && req.method === "GET")
      return Response.json({
        order_number: "<b>100001</b>",
        amount: { formatted: "10 Kč" },
        status: "pending",
      });
    if (p === "/link-grants" && req.method === "POST") {
      const link = (
        JSON.parse(calls.at(-1)?.body || "{}") as { link?: { kind?: string; token?: string } }
      ).link;
      if (link?.kind === "withdrawal_request")
        return Response.json(
          { resource: { kind: "withdrawal_request" } },
          { status: 201, headers: { "x-link-grant": LINK_GRANT } },
        );
      const token = link?.token;
      if (token === LINK_THROWS) throw new Error(`upstream failed for /o/${token}`);
      const id = token === ORDER_LINK ? ORDER_ID : token === EVIL_LINK ? "//evil.example" : null;
      if (!id) return Response.json({ code: "not_found", detail: `no ${token}` }, { status: 404 });
      return Response.json(
        { resource: { kind: "order", id } },
        { status: 201, headers: { "x-link-grant": LINK_GRANT } },
      );
    }
    if (p === "/checkout" && req.headers.get("x-cart-token") === REVOKED_CAPABILITY)
      return Response.json({ code: "not_found" }, { status: 404 });
    if (p.startsWith("/checkout") || p.startsWith("/orders/"))
      return Response.json({ path: p, cart_seen: req.headers.get("x-cart-token") });
    // WP18: newsletter links (token "a…a" is valid, anything else is not).
    if (p === "/newsletter/click") {
      const q = new URL(req.url).searchParams;
      return q.get("s") === "good"
        ? Response.json({ url: q.get("u") })
        : Response.json({ code: "not_found" }, { status: 404 });
    }
    if (
      ["/newsletter/unsubscribe", "/newsletter/confirmation", "/newsletter/resubscribe"].includes(p)
    ) {
      const token = (JSON.parse(calls.at(-1)?.body || "{}") as { token?: string }).token;
      return token === "a".repeat(64)
        ? Response.json({ status: "ok" }, { status: p.endsWith("resubscribe") ? 202 : 200 })
        : Response.json({ code: "not_found" }, { status: 404 });
    }
    if (p === "/watch/subscribe") {
      const body = JSON.parse(calls.at(-1)?.body || "{}") as {
        email?: string;
        variant_id?: string;
      };
      if (body.variant_id === "v-gone")
        return Response.json({ code: "not_found" }, { status: 404 });
      if (body.variant_id === "v-busy")
        return Response.json({ code: "rate_limited" }, { status: 429 });
      if (!body.email?.includes("@"))
        return Response.json({ code: "invalid_email" }, { status: 422 });
      return Response.json({ status: "accepted" }, { status: 202 });
    }
    if (p === "/newsletter/subscribe")
      return Response.json(
        { tenant, body: JSON.parse(calls.at(-1)?.body || "null") },
        { status: 202 },
      );
    return Response.json({ code: "not_found" }, { status: 404 });
  };
  return { fn, calls };
}
