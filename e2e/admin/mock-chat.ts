import type { Page } from "@playwright/test";
import { lookPreviewScript } from "../../apps/edge/src/look-preview.ts";

export const TENANT = "0193d1f0-0000-7000-8000-000000000001";
const OTHER = "0193d1f0-0000-7000-8000-000000000002";
const STARTED = Date.now() - 60_000;
export const at = (seconds: number) => new Date(STARTED + seconds * 1000).toISOString();
export const id = (kind: "a" | "b" | "c" | "d", n: number) =>
  `0193d1f0-0000-7000-8000-0000000${kind}0${String(n).padStart(3, "0")}`;

type Json = Record<string, unknown>;
export type Version = ReturnType<typeof version>;
export type Run = ReturnType<typeof run>;

export const version = (number: number, more: Json = {}) => ({
  id: id("a", number),
  number,
  origin: "custom",
  change: "ai",
  status: "ready",
  artifact_id: `a${number}` as string | null,
  created_by: "owner",
  created_at: at(number),
  status_changed_at: at(number),
  published_at: null as string | null,
  active: false,
  has_source: true,
  failures: [],
  ...more,
});
export const live = () =>
  version(1, {
    change: "default",
    status: "published",
    active: true,
    created_at: at(-9000),
    published_at: at(-9000),
  });

export const run = (n: number, more: Json = {}) => ({
  id: id("b", n),
  prompt: `Wish ${n}`,
  status: "succeeded",
  cancel_requested: false,
  base_revision_id: id("a", 1),
  revision_id: id("a", 11 + n) as string | null,
  revision_number: (11 + n) as number | null,
  turns: 3,
  checks_run: 1,
  tokens: 1,
  cost_micros: 1,
  error: null as string | null,
  created_by: "owner",
  created_at: at(10.5 + n),
  updated_at: new Date().toISOString(),
  insight_id: null as string | null,
  test_goal: null,
  continues_run_id: (n > 1 ? id("b", n - 1) : null) as string | null,
  chain_id: id("b", 1),
  pictures: [] as { id: string; name: string }[],
  ...more,
});

export const TOKENS = {
  colors: {
    buy: "#2448c9",
    "buy-hover": "#1c3aa8",
    background: "#ffffff",
    foreground: "#111317",
    identity: "#111317",
  },
  fonts: { sans: "Figtree, sans-serif" },
  radius: { md: "12px" },
};

export const NOW = { theme: id("a", 1), look: null as string | null, home: id("d", 1) };
export const MADE = { theme: id("a", 1), look: id("c", 2), home: id("d", 2) };

export interface Shop {
  versions: Version[];
  runs: Run[];
  steps: { tool: string; ok: boolean; at: string; detail: string }[];
  summary?: string;
  report?: Json;
  answer: Json;
  next?: () => Run;
  look: Json;
  home: Json;
  refuse: Record<string, { status: number; code: string }>;
  more: Json;
  slow: Partial<
    Record<"versions" | "link" | "page" | "sorting" | "start" | "discard", Promise<void>>
  >;
  provider: string;
  role: string;
  used: number;
  storefront?: string;
  sent: string[];
  bodies: Record<string, Json>;
  headers: Record<string, string | undefined>;
  loads: string[];
}

const words = {
  h1: "Nové kúsky",
  button: "Nakupovať",
  products: ["Ľanové tričko", "Plátená taška", "Čiapka", "Mikina"],
};
const page = (number: string, path: string) => `<!doctype html>
<html lang="sk"><title>Shop</title><meta name="viewport" content="width=device-width">
<style>
  :root { --color-buy: #2448c9; --color-background: #fff; --radius-md: 12px }
  body { margin: 0; font: 18px system-ui, sans-serif; color: #111317; background: var(--color-background) }
  header, main { max-width: 1180px; margin: auto; padding: 20px }
  header { display: flex; justify-content: space-between; font-weight: 700 }
  a { color: inherit }
  section { background: #f2f3f5; border-radius: var(--radius-md); padding: 56px 32px }
  h1 { font-size: 44px; margin: 0 0 20px }
  .buy { background: var(--color-buy); color: #fff; border: 0; font: inherit; font-weight: 700;
         padding: 14px 24px; border-radius: var(--radius-md) }
  ul { list-style: none; padding: 0; display: grid; gap: 16px; margin-top: 24px;
       grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)) }
  li div { aspect-ratio: 1; background: #dfe3e8; border-radius: var(--radius-md); margin-bottom: 8px }
</style>
<header><span>Lnen &amp; Co.</span><a href="/c/bags">Tašky</a></header>
<main><section id="hero"><h1>${number === "1" ? words.h1 : `Verzia ${number}`}</h1>
  <button class="buy" type="button">${words.button}</button></section>
  <p data-path>${path}</p>
  <ul>${words.products.map((p) => `<li><div></div>${p}</li>`).join("")}</ul></main>
<script>
  addEventListener("message", ({ data }) => {
    for (const { part, text } of data.texts ?? [])
      if (part === "heading") document.querySelector("h1").textContent = text;
    for (const group of [["colors", "--color-"], ["radius", "--radius-"]])
      for (const [key, value] of Object.entries(data.tokens?.[group[0]] ?? {}))
        document.documentElement.style.setProperty(group[1] + key, value);
    if (data.type === "edit-reload") location.reload();
  });
  parent.postMessage({ type: "look-preview-ready", path: location.pathname }, "*");
</script></html>`;

export async function openChat(
  tab: Page,
  given: Partial<Shop> = {},
  { locale = "en", path = "/themes/edit" } = {},
): Promise<Shop> {
  const shop: Shop = {
    versions: [live()],
    runs: [],
    steps: [],
    answer: { answer: "needs_edit" },
    look: {},
    home: {},
    refuse: {},
    more: {},
    slow: {},
    provider: "fake",
    role: "owner",
    used: 760_000,
    sent: [],
    bodies: {},
    headers: {},
    loads: [],
    ...given,
  };
  const cors = {
    "access-control-allow-origin": "*",
    "access-control-allow-headers": "*",
    "access-control-allow-methods": "*",
  };
  const now = Math.floor(Date.now() / 1000);
  const claims = { sub: "owner", email: "owner@lnen.example", exp: now + 3600, iat: now };
  const part = (v: object) => Buffer.from(JSON.stringify(v)).toString("base64url");
  const publish = (number: number | undefined) => {
    shop.versions = shop.versions.map((v) => {
      if (v.number === number)
        return { ...v, status: "published", active: true, published_at: at(100) };
      return v.active
        ? { ...v, status: "superseded", active: false, status_changed_at: at(99) }
        : v;
    });
    return shop.versions.find((v) => v.number === number);
  };
  const change = (runId: string | undefined, status: string) => {
    shop.runs = shop.runs.map((r) => (r.id === runId ? { ...r, status } : r));
    return shop.runs.find((r) => r.id === runId);
  };
  const answer = (method: string, url: string): unknown => {
    const [, kind, which, action] =
      url.match(/^\/themes\/(revisions|ai-runs)\/([^/]+)(?:\/(\w+))?$/) ?? [];
    if (kind === "ai-runs" && action)
      return change(which, `${action === "cancel" ? "cancell" : action}ed`);
    if (kind === "ai-runs")
      return {
        run: shop.runs.find((r) => r.id === which),
        steps: shop.steps,
        summary: shop.summary ?? null,
        diff: "+++ b/src/pages/index.astro\n+<p>x</p>\n",
        report: shop.report ?? null,
        limits: { max_turns: 25, max_checks: 4 },
      };
    if (action === "publish") return publish(shop.versions.find((v) => v.id === which)?.number);
    if (kind === "revisions") return { tokens: TOKENS, lost_sections: [], checks: {} };
    const call = `${method} ${url}`;
    if (call === "POST /themes/ai-runs" && shop.next) {
      const started = shop.next();
      shop.runs = [started, ...shop.runs.filter((r) => r.id !== started.id)];
      return started;
    }
    const answers: Record<string, unknown> = {
      "GET /me": {
        user_id: "owner",
        email: claims.email,
        is_superadmin: false,
        memberships: [
          { tenant_id: TENANT, name: "Lnen & Co.", slug: "demo", role: shop.role },
          { tenant_id: OTHER, name: "Second", slug: "second", role: shop.role },
        ],
      },
      "GET /themes/revisions": { items: shop.versions },
      "GET /themes/ai-runs": { items: shop.runs, provider: shop.provider },
      "POST /themes/ai-wishes": shop.answer,
      "POST /themes/ai-pictures": { id: crypto.randomUUID() },
      "GET /ai/usage": {
        provider: shop.provider,
        model: "fake",
        month_start: at(0),
        tokens_used: shop.used,
        tokens_quota: 2_000_000,
        cost_micros: 0,
        by_feature: [],
      },
      "GET /themes/look": {
        revision_id: id("a", 1),
        version: null,
        tokens: TOKENS,
        fonts: ["Figtree, sans-serif"],
        contrast: [
          { text: "foreground", on: "background", min: 4.5 },
          { text: "buy-label", on: "buy", min: 4.5 },
        ],
        theme_test: null,
        ...shop.look,
      },
      "POST /themes/direct-changes": MADE,
      "GET /home": {
        revision: { live: id("d", 1), draft: null },
        current: { live: id("d", 1), draft: null },
        hero: {},
        sections: [
          { id: "featured", type: "products", layout: "row", source: { kind: "automatic" } },
        ],
        draft: null,
        supported_sections: ["hero", "products"],
        components: [],
        missing_translations: [],
        empty_sections: [],
        standard: {
          title: { cs: "Nové kousky", sk: "Nové kúsky" },
          subtitle: { cs: "Demo", sk: "Demo" },
          cta: { cs: "Nakupovat", sk: "Nakupovať" },
        },
        ...shop.home,
      },
      ...shop.more,
    };
    return answers[call] ?? (method === "GET" ? { items: [] } : undefined);
  };
  await tab.addInitScript((l) => localStorage.setItem("admin.locale", l), locale);
  await tab.route("**/api/auth/token", (route) =>
    route.fulfill({ json: { token: `${part({ alg: "EdDSA" })}.${part(claims)}.x` } }),
  );
  await tab.route(/\/\/api\.[^/]+\//, async (route) => {
    const request = route.request();
    const { pathname, port, protocol } = new URL(request.url());
    const url = pathname.replace("/admin/v1", "");
    const call = `${request.method()} ${url}`;
    if (request.method() === "OPTIONS") return route.fulfill({ headers: cors, status: 204 });
    if (url.endsWith("/themes/revisions")) await shop.slow.versions;
    if (url.endsWith("/preview")) {
      if (url === "/home/preview") shop.bodies[call] = request.postDataJSON();
      await shop.slow.link;
      const theme = url === "/home/preview" ? String(shop.look.revision_id) : url;
      const number = shop.versions.find((v) => theme.includes(v.id))?.number ?? 1;
      const address = `${protocol}//preview-${number}--demo.localhost:${port}/?preview_token=t`;
      return route.fulfill({ headers: cors, json: { url: address, expires_at: at(9000) } });
    }
    if (request.method() !== "GET") {
      shop.sent.push(call);
      shop.headers[call] = request.headers()["x-tenant-id"];
      const type = request.headers()["content-type"] ?? "";
      if (type.includes("json")) shop.bodies[call] = request.postDataJSON() ?? {};
    }
    if (call === "POST /themes/ai-wishes") await shop.slow.sorting;
    if (call === "POST /themes/ai-runs") await shop.slow.start;
    if (url.endsWith("/discard")) await shop.slow.discard;
    const no =
      request.postData() === "broken" ? { status: 422, code: "corrupt_image" } : shop.refuse[call];
    if (no)
      return route.fulfill({
        headers: cors,
        status: no.status,
        contentType: "application/problem+json",
        json: { type: "about:blank", title: "Refused", ...no },
      });
    const json = answer(request.method(), url);
    return json === undefined
      ? route.fulfill({ headers: cors, status: 204 })
      : route.fulfill({ headers: cors, json });
  });
  await tab.route(/\/\/preview-\d+--/, async (route) => {
    const url = new URL(route.request().url());
    if (url.pathname === "/_p/look-preview.js")
      return route.fulfill({
        contentType: "text/javascript",
        body: lookPreviewScript(new URL(tab.url()).origin),
      });
    const number = url.host.match(/^preview-(\d+)--/)?.[1] ?? "1";
    if (number !== "1") await shop.slow.page;
    shop.loads.push(`${number} ${url.pathname}`);
    return route.fulfill({
      contentType: "text/html; charset=utf-8",
      body: shop.storefront ?? page(number, url.pathname),
    });
  });
  await tab.goto(path);
  return shop;
}
