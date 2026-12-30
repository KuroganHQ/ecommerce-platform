import type { Page, Route } from "@playwright/test";

const SHOPS = {
  "0193d1f0-0000-7000-8000-000000000001": "Demo",
  "0193d1f0-0000-7000-8000-000000000002": "Other",
};
export const [DEMO = ""] = Object.keys(SHOPS);
export const at = (minutes: number) => new Date(Date.now() + minutes * 60_000).toISOString();
export const id = (kind: "a" | "b" | "c", n: number) =>
  `0193d1f0-0000-7000-8000-0000000${kind}00${n}`;

export type Json = Record<string, unknown>;

export const version = (number: number, more: Json = {}) => ({
  id: id("a", number),
  number,
  origin: "custom",
  change: "ai",
  status: "ready",
  artifact_id: `a${number}`,
  created_by: "owner",
  created_at: at(number - 60),
  status_changed_at: at(number - 60),
  published_at: null,
  active: false,
  has_source: true,
  failures: [],
  ...more,
});
export const live = version(1, { change: "default", status: "published", active: true });

export const run = (n: number, more: Json = {}) => ({
  id: id("b", n),
  prompt: `Request ${n}`,
  status: "succeeded",
  cancel_requested: false,
  base_revision_id: live.id,
  revision_id: id("a", n + 1),
  revision_number: n + 1,
  turns: 1,
  checks_run: 1,
  tokens: 1,
  cost_micros: 1,
  error: null,
  created_by: "owner",
  created_at: at(n - 59.5),
  updated_at: at(n - 58),
  insight_id: null,
  test_goal: "add_to_cart",
  continues_run_id: null,
  chain_id: id("b", 1),
  pictures: [],
  ...more,
});

export const liveLook = (colors: Json = { buy: "#2448c9", card: "#ffffff" }): Json => ({
  revision_id: live.id,
  version: null,
  tokens: { colors, fonts: { sans: "Georgia, serif" }, radius: { md: "8px" } },
  fonts: ["Georgia, serif", "Verdana, sans-serif"],
  contrast: [],
  theme_test: null,
});

export const emptyHome = {
  revision: { live: null, draft: null },
  current: { live: null, draft: null },
  hero: { title: { cs: "Nová kolekce" } },
  sections: [],
  draft: null,
  supported_sections: ["hero"],
  components: [],
  missing_translations: [],
  empty_sections: [],
  standard: { title: { cs: "Nová kolekce" }, subtitle: {}, cta: { cs: "Nakupovat" } },
  hero_test: null,
  home_test: null,
};

export const market = {
  id: id("c", 8),
  code: "cz",
  name: "Czechia",
  currency: "CZK",
  country_codes: ["CZ"],
  default_locale: "cs",
  locales: ["cs"],
  is_default: true,
  has_orders: true,
  tax_mode: "inclusive",
  returns: { days: null, free: false },
  created_at: at(-9999),
};

export interface Shop {
  role: string;
  provider: string;
  estimate: Json;
  runs: Json[];
  versions: Json[];
  markets: Json[];
  experiments: Json[];
  details: Record<string, Json>;
  home: Json;
  looks: Json[];
  look: Json;
  sent: { path: string; shop: string | undefined; body: unknown }[];
  answer: (path: string) => Promise<{ status: number; json: Json } | "lost" | undefined>;
}

const cors = {
  "access-control-allow-origin": "*",
  "access-control-allow-headers": "*",
  "access-control-allow-methods": "*",
};

export async function admin(page: Page, more: Partial<Shop> = {}, locale = "en"): Promise<Shop> {
  const shop: Shop = {
    role: "owner",
    provider: "fake",
    estimate: { buyers: 229, days: 56, weeks: 8, fits: true, cookie_page_ready: true },
    runs: [],
    versions: [live],
    markets: [market],
    experiments: [],
    details: {},
    home: emptyHome,
    looks: [],
    look: liveLook(),
    sent: [],
    answer: async () => undefined,
    ...more,
  };
  const claims = {
    sub: "owner",
    email: "owner@lnen.example",
    exp: Math.floor(Date.now() / 1000) + 3600,
    iat: Math.floor(Date.now() / 1000),
  };
  const part = (v: object) => Buffer.from(JSON.stringify(v)).toString("base64url");
  const reads = (path: string, tenant: string | undefined): Json | undefined => {
    const mine = tenant === DEMO;
    const list = (items: Json[]) => ({ items: mine ? items : [] });
    const wanted = path.split("/").at(-1);
    if (path.endsWith("/v1/me"))
      return {
        user_id: "owner",
        email: claims.email,
        is_superadmin: false,
        memberships: Object.entries(SHOPS).map(([tenant_id, name]) => ({
          tenant_id,
          name,
          slug: name.toLowerCase(),
          role: shop.role,
        })),
      };
    if (path.endsWith("/experiments/estimate")) return shop.estimate;
    if (path.endsWith("/themes/revisions")) return list(shop.versions);
    if (path.endsWith("/look/versions")) return list(shop.looks);
    if (path.endsWith("/look/usage")) return { usage: { unused: [], fixed_buy_label: false } };
    if (path.endsWith("/themes/look")) return shop.look;
    if (path.endsWith("/ai-runs")) return { ...list(shop.runs), provider: shop.provider };
    if (path.includes("/ai-runs/"))
      return {
        run: shop.runs.find((r) => r.id === wanted),
        steps: [],
        summary: "The button is bigger.",
        diff: null,
        report: {
          failures: [],
          steps: [
            {
              name: "budget",
              status: "passed",
              pages: [
                { path: "/", kind: "home" },
                { path: "/c/bags", kind: "category" },
                { path: "/p/yoga", kind: "product" },
              ],
            },
          ],
        },
        limits: { max_turns: 25, max_checks: 4 },
      };
    if (path.endsWith("/experiments")) return list(shop.experiments);
    if (path.includes("/experiments/"))
      return {
        experiment: shop.experiments.find((e) => e.id === wanted),
        readout: null,
        ...shop.details[wanted ?? ""],
      };
    if (path.endsWith("/home")) return shop.home;
    if (path.endsWith("/markets")) return list(shop.markets);
    return undefined;
  };
  const api = async (route: Route) => {
    const request = route.request();
    const { pathname, port, protocol } = new URL(request.url());
    const tenant = request.headers()["x-tenant-id"];
    if (request.method() === "OPTIONS") return route.fulfill({ headers: cors, status: 204 });
    const link = pathname.match(/\/revisions\/([^/]+)\/preview$/)?.[1];
    if (link) {
      const number = shop.versions.find((v) => v.id === link)?.number;
      const url = `${protocol}//preview-${number}--demo.localhost:${port}/?preview_token=live`;
      return route.fulfill({ headers: cors, json: { url, expires_at: at(60) } });
    }
    if (pathname.endsWith("/home/preview")) {
      const { locale: wanted } = request.postDataJSON();
      const speaks = shop.markets.filter((m) => (m.locales as string[]).includes(wanted));
      const shown = speaks.find((m) => m.default_locale === wanted) ?? speaks[0];
      const number = shop.versions.find((v) => v.active)?.number;
      const path = shown?.default_locale === wanted ? "/" : `/${wanted}/`;
      const url = `${protocol}//preview-${number}-home--${shown?.code}.localhost:${port}${path}?preview_token=draft`;
      return route.fulfill({ headers: cors, json: { url, expires_at: at(60) } });
    }
    if (request.method() === "POST")
      shop.sent.push({ path: pathname, shop: tenant, body: request.postDataJSON() });
    const special = await shop.answer(`${request.method()} ${pathname}`);
    if (special === "lost") return route.abort();
    if (special)
      return route.fulfill({
        headers: cors,
        status: special.status,
        contentType: special.status < 400 ? "application/json" : "application/problem+json",
        body: JSON.stringify(special.json),
      });
    const json = reads(pathname, tenant);
    return route.fulfill(
      json ? { headers: cors, json } : { headers: cors, status: 404, json: { code: "not_found" } },
    );
  };
  await page.addInitScript(
    ([l, t]) => {
      localStorage.setItem("admin.locale", l);
      if (!localStorage.getItem("admin.tenant")) localStorage.setItem("admin.tenant", t);
    },
    [locale, DEMO] as const,
  );
  await page.route("**/api/auth/token", (route) =>
    route.fulfill({ json: { token: `${part({ alg: "EdDSA" })}.${part(claims)}.x` } }),
  );
  await page.route(/\/\/api\.[^/]+\//, api);
  await page.route(/\/\/preview-\d+(-home)?--/, (route) => {
    const url = new URL(route.request().url());
    return route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><html lang="en"><title>Shop</title><main>
        <h1>Version ${url.searchParams.get("preview_token") === "draft" ? 100 : url.host.match(/^preview-(\d+)/)?.[1]}</h1><p>${url.pathname}</p></main>
        <script>
          addEventListener("message", ({ data }) => {
            const spoken = (/^\\/([a-z]{2})(?=\\/|$)/.exec(location.pathname) ?? [])[1];
            for (const { part, text, locale } of data.texts ?? [])
              if (part === "heading" && (spoken || data.marketLocale) === locale) document.querySelector("h1").textContent = text;
            for (const [key, value] of Object.entries(data.tokens?.colors ?? {}))
              document.documentElement.style.setProperty("--color-" + key, value);
          });
          parent.postMessage({ type: "look-preview-ready" }, "*");
        </script></html>`,
    });
  });
  return shop;
}
