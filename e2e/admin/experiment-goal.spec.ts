import { expect, type Page, type Route, test } from "@playwright/test";

const SHOPS = {
  "0193d1f0-0000-7000-8000-000000000001": "Demo",
  "0193d1f0-0000-7000-8000-000000000002": "Other",
};
const [DEMO = ""] = Object.keys(SHOPS);
const at = (minutes: number) => new Date(Date.now() + minutes * 60_000).toISOString();
const id = (kind: "a" | "b" | "c", n: number) => `0193d1f0-0000-7000-8000-0000000${kind}00${n}`;

type Json = Record<string, unknown>;

const version = (number: number, more: Json = {}) => ({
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
const live = version(1, { change: "default", status: "published", active: true });

const run = (n: number, more: Json = {}) => ({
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

interface Shop {
  role: string;
  provider: string;
  estimate: Json;
  runs: Json[];
  versions: Json[];
  experiments: Json[];
  looks: Json[];
  sent: { path: string; shop: string | undefined; body: unknown }[];
  answer: (path: string) => Promise<{ status: number; json: Json } | undefined>;
}

const cors = {
  "access-control-allow-origin": "*",
  "access-control-allow-headers": "*",
  "access-control-allow-methods": "*",
};

async function admin(page: Page, more: Partial<Shop> = {}, locale = "en"): Promise<Shop> {
  const shop: Shop = {
    role: "owner",
    provider: "fake",
    estimate: { buyers: 229, days: 56, weeks: 8, fits: true },
    runs: [],
    versions: [live],
    experiments: [],
    looks: [],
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
  const reads = (path: string, tenant: string | undefined): Json => {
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
      return { experiment: shop.experiments.find((e) => e.id === wanted), readout: null };
    return { items: [] };
  };
  const api = async (route: Route) => {
    const request = route.request();
    const { pathname, port, protocol } = new URL(request.url());
    const tenant = request.headers()["x-tenant-id"];
    if (request.method() === "OPTIONS") return route.fulfill({ headers: cors, status: 204 });
    const link = pathname.match(/\/revisions\/([^/]+)\/preview$/)?.[1];
    if (link) {
      const number = shop.versions.find((v) => v.id === link)?.number;
      const url = `${protocol}//preview-${number}--demo.localhost:${port}/?preview_token=t`;
      return route.fulfill({ headers: cors, json: { url, expires_at: at(60) } });
    }
    if (request.method() === "POST")
      shop.sent.push({ path: pathname, shop: tenant, body: request.postDataJSON() });
    const special = await shop.answer(`${request.method()} ${pathname}`);
    if (special)
      return route.fulfill({
        headers: cors,
        status: special.status,
        contentType: special.status < 400 ? "application/json" : "application/problem+json",
        body: JSON.stringify(special.json),
      });
    return route.fulfill({ headers: cors, json: reads(pathname, tenant) });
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
  await page.route(/\/\/preview-\d+--/, (route) => {
    const url = new URL(route.request().url());
    return route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><html lang="en"><title>Shop</title><main>
        <h1>Version ${url.host.match(/^preview-(\d+)--/)?.[1]}</h1><p>${url.pathname}</p></main></html>`,
    });
  });
  return shop;
}

const main = (page: Page) => page.getByRole("main");
const button = (page: Page, name: string) =>
  main(page).getByRole("button", { name, exact: true });
const describe = (page: Page) => page.getByRole("textbox", { name: "What should be different?" });

test("a goal and a description start a version for a test", async ({ page }) => {
  const shop = await admin(page);
  shop.answer = async (path) => {
    if (!path.startsWith("POST") || !path.endsWith("/ai-runs")) return undefined;
    shop.runs = [run(1, { status: "running", revision_id: null, revision_number: null })];
    return { status: 201, json: shop.runs[0] ?? {} };
  };
  await page.goto("/experiments");
  await main(page).getByRole("link", { name: "Start from a goal" }).first().click();
  await expect(page).toHaveURL(/\/experiments\/new$/);
  await expect(
    main(page).getByText("Estimate: the first result is possible after about 8 weeks."),
  ).toBeVisible();
  await page.getByRole("radio", { name: "People find a product faster" }).check();
  await describe(page).fill("Show the categories with pictures");
  await button(page, "Prepare the new version").click();
  await expect(page).toHaveURL(new RegExp(`/experiments/new/${id("b", 1)}$`));
  expect(shop.sent).toEqual([
    {
      path: "/admin/v1/themes/ai-runs",
      shop: DEMO,
      body: { prompt: "Show the categories with pictures", test_goal: "find_products" },
    },
  ]);
  await expect(main(page).getByRole("status").first()).toHaveText("AI is reading your theme.");
});
