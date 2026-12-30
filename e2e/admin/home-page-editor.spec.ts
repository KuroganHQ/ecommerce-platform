import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { expect, type Locator, type Page, type Route, test } from "@playwright/test";
import { lookPreviewScript } from "../../apps/edge/src/look-preview.ts";
import { tabTo } from "../keyboard";
import { expectAccessible, openPage, root, tooWide } from "./support.ts";

const SHOPS = ["0193d1f0-0000-7000-8000-000000000001", "0193d1f0-0000-7000-8000-000000000002"];
const [CZ, SK] = ["0193d1f0-0000-7000-8000-0000000000c1", "0193d1f0-0000-7000-8000-0000000000c2"];
const TYPES = ["hero", "categories", "products", "for_you", "blog", "text_picture"];

type Section = Record<string, unknown> & { id: string; type: string };
interface Content {
  hero: { title?: Record<string, string> };
  sections: Section[];
}
interface Revision {
  live: string | null;
  draft: string | null;
}
interface Entry {
  label_i18n: Record<string, string>;
  link: { type: "url"; url: string };
  children?: Entry[];
}
interface ShopPage {
  id: string;
  kind: "page" | "legal" | "blog_post";
  status?: "draft";
  translations: { locale: string; title: string; slug: string; blocks: object[] }[];
}
interface Shop {
  name: string;
  role?: string;
  menus?: Record<string, Entry[]>;
  hiddenEntries?: number;
  pages?: ShopPage[];
  puts?: string[];
  ai?: { provider?: string; tokens_used?: number };
  askedAi?: number;
  live: Content;
  draft?: Content;
  revision: Revision;
  liveChanged?: boolean;
  madeFrom?: string | null;
  changedBy?: string;
  supported: string[];
  components?: object[];
  test?: { id: string; name: string };
  pageTest?: { id: string; name: string };
  made?: Record<string, unknown>;
  tests?: { status: number; code?: string; field?: string; hold?: Promise<void> };
  asked: unknown[];
  picture?: "processing" | "ready";
  categories?: { id: string; name: string }[];
  products?: string[];
  missing?: (page: Content) => { section: string; locale: string }[];
  versions?: object[];
  old?: { id: string; page: Content };
  reading?: Promise<"lost" | undefined>;
  lost?: Section[] | "unknown";
  storefront?: (s: Shop, locale: string, path: string) => string;
  saves: (Content & { revision: Revision })[];
  refuse?: (page: Content) => { status: number; code: string; field?: string } | undefined;
  hold?: Promise<void>;
}

const standard = (title: string): Content => ({
  hero: { title: { cs: title } },
  sections: [
    { id: "categories", type: "categories", layout: "large" },
    { id: "featured", type: "products", layout: "row", source: { kind: "automatic" } },
    { id: "for-you", type: "for_you" },
    { id: "home-blog", type: "blog", heading: { cs: "Čtení" } },
  ],
});
const shop = (name: string): Shop => ({
  name,
  live: standard(name),
  revision: { live: null, draft: null },
  supported: TYPES,
  asked: [],
  saves: [],
});
const THEMES = ["0193d1f0-0000-7000-8000-0000000000d1", "0193d1f0-0000-7000-8000-0000000000d2"];
const TEST = "0193d1f0-0000-7000-8000-0000000000e1";
const WHEN = "2026-12-20T10:00:00Z";
const version = (number: number, status: string, active: boolean) => ({
  id: THEMES[number - 1],
  number,
  status,
  active,
  origin: "custom",
  change: "upload",
  has_source: true,
  failures: [],
  artifact_id: String(number).repeat(32),
  created_by: "owner",
  created_at: WHEN,
  status_changed_at: WHEN,
  published_at: active ? WHEN : null,
});
const HOME_TEST = "0193d1f0-0000-7000-8000-0000000000e2";
const homeTest = (page: Content, more: object = {}) => ({
  id: HOME_TEST,
  name: "home",
  version: 1,
  status: "draft",
  stop_reason: null,
  promoted_at: null,
  change: { kind: "home", ...page },
  created_at: WHEN,
  started_at: null,
  stopped_at: null,
  ...more,
});
const WON = { status: "stopped", stop_reason: "promoted", stopped_at: WHEN, promoted_at: WHEN };
let count = 0;
const nextId = () => `0193d1f0-0000-7000-8000-${String(++count).padStart(12, "0")}`;

async function open(page: Page, shops: Shop[], language = "en", at = "/home-page") {
  const cors = {
    "access-control-allow-origin": "*",
    "access-control-allow-headers": "*",
    "access-control-allow-methods": "*",
  };
  const part = (v: object) => Buffer.from(JSON.stringify(v)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const claims = { sub: "owner", email: "owner@lnen.example", exp: now + 3600, iat: now };
  await page.addInitScript((l) => localStorage.setItem("admin.locale", l), language);
  await page.route("**/api/auth/token", (route) =>
    route.fulfill({ json: { token: `${part({ alg: "EdDSA" })}.${part(claims)}.x` } }),
  );
  const refuse = (route: Route, status: number, code: string, field?: string) =>
    route.fulfill({
      headers: cors,
      status,
      contentType: "application/problem+json",
      json: { type: "about:blank", title: "Refused", status, code, field },
    });
  await page.route(/\/\/api\.[^/]+\//, async (route) => {
    const request = route.request();
    const { pathname, port, protocol, searchParams } = new URL(request.url());
    const call = `${request.method()} ${pathname.replace("/admin/v1", "")}`;
    const s = shops[SHOPS.indexOf(request.headers()["x-tenant-id"] ?? "")] ?? shops[0];
    if (request.method() === "OPTIONS" || !s) return route.fulfill({ headers: cors });
    const json = (body: unknown) => route.fulfill({ headers: cors, json: body });
    const [, group, key = ""] = pathname.replace("/admin/v1", "").split("/");
    const record = (p: ShopPage) => ({
      status: "published",
      ...p,
      published_at: WHEN,
      updated_at: WHEN,
    });
    const menu = (handle: string) => ({
      id: handle,
      handle,
      items: s.menus?.[handle] ?? [],
      targets: [],
      updated_at: WHEN,
    });
    if (request.method() === "PUT" && s.puts) s.puts.push(pathname.replace("/admin/v1", ""));
    if (group === "menus" && s.menus) {
      if (request.method() === "GET") return json({ items: Object.keys(s.menus).map(menu) });
      s.menus[key] = request.postDataJSON().items;
      return json(menu(key));
    }
    if (group === "pages" && s.pages) {
      const found = s.pages.find((x) => x.id === key);
      if (!found)
        return json({
          items: s.pages.map((x) => ({
            ...record(x),
            title: Object.fromEntries(x.translations.map((tr) => [tr.locale, tr.title])),
            slug: Object.fromEntries(x.translations.map((tr) => [tr.locale, tr.slug])),
          })),
        });
      if (request.method() === "PUT") Object.assign(found, request.postDataJSON());
      return json(record(found));
    }
    if (group === "brand" && s.menus) {
      if (key === "name") s.name = request.postDataJSON().name;
      return json({ name: s.name, logo_asset_id: null, logo_in_shop: false });
    }
    switch (call) {
      case "GET /me":
        return json({
          user_id: "owner",
          email: claims.email,
          is_superadmin: false,
          memberships: shops.map((x, i) => ({
            tenant_id: SHOPS[i],
            name: x.name,
            slug: `shop${i}`,
            role: x.role ?? "owner",
          })),
        });
      case "GET /markets":
        return json({
          items: [
            { id: CZ, name: "Czechia", is_default: true, default_locale: "cs", locales: ["cs"] },
            { id: SK, name: "Slovakia", default_locale: "sk", locales: ["sk", "en"] },
          ],
        });
      case "GET /categories":
        return json({
          items: (s.categories ?? []).map(({ id, name }) => ({
            id,
            children: [],
            translations: [{ locale: "cs", name, slug: id }],
          })),
        });
      case "GET /products":
        return json({
          items: (s.products ?? []).map((id, i) => ({ id, name: { cs: `Product ${i + 1}` } })),
        });
      case "GET /assets":
        return json({
          items: s.picture
            ? [{ id: CZ, filename: "banner.png", status: s.picture, variants: [] }]
            : [],
        });
      case "GET /home":
        await s.hold;
        return json({
          ...s.live,
          draft: s.draft
            ? { id: s.revision.draft, live_changed: s.madeFrom !== undefined, ...s.draft }
            : null,
          revision: { ...s.revision, ...(s.madeFrom !== undefined && { live: s.madeFrom }) },
          current: s.revision,
          changed_by: s.changedBy ?? null,
          supported_sections: s.supported,
          components: s.components ?? [],
          missing_translations: s.missing?.(s.draft ?? s.live) ?? [],
          empty_sections: [{ section: "home-blog", market: SK, reason: "no_posts" }],
          standard: {
            title: { cs: "Vítejte", sk: "Vitajte", en: "Welcome", ...s.live.hero.title },
            subtitle: {},
            cta: {},
          },
          hero_test: s.test ?? null,
          home_test: s.pageTest ?? null,
          winner_since: null,
        });
      case "PUT /home/draft": {
        const { hero, sections, revision } = request.postDataJSON();
        s.saves.push({ hero, sections, revision });
        await s.hold;
        const no = s.refuse?.({ hero, sections });
        if (no) return refuse(route, no.status, no.code, no.field);
        if (revision.draft !== s.revision.draft) return refuse(route, 409, "home_draft_changed");
        if (!revision.draft && revision.live !== s.revision.live)
          return refuse(route, 409, "home_draft_changed");
        if (s.test && JSON.stringify(hero) !== JSON.stringify(s.live.hero))
          return refuse(route, 409, "hero_test_running");
        s.draft = { hero, sections };
        s.madeFrom = revision.live === s.revision.live ? undefined : revision.live;
        s.revision = { ...s.revision, draft: nextId() };
        return json({ id: s.revision.draft });
      }
      case "DELETE /home/draft":
        if (searchParams.get("draft") !== s.revision.draft)
          return refuse(route, 409, "home_draft_changed");
        s.draft = undefined;
        s.madeFrom = undefined;
        s.revision = { ...s.revision, draft: null };
        return route.fulfill({ headers: cors, status: 204 });
      case "POST /home/publish":
        if (request.postDataJSON().draft !== s.revision.draft || !s.draft)
          return refuse(route, 409, "home_draft_changed");
        if (request.postDataJSON().revision.live !== s.revision.live)
          return refuse(route, 409, "home_live_changed");
        s.live = s.draft;
        s.revision = { live: s.revision.draft, draft: null };
        s.draft = undefined;
        s.madeFrom = undefined;
        return route.fulfill({ headers: cors, status: 204 });
      case "POST /home/preview": {
        const { locale, market } = request.postDataJSON();
        return json({
          url: `${protocol}//preview-1--${market === SK ? "sk" : "cz"}.localhost:${port}/${locale}?preview_token=t`,
          expires_at: new Date(Date.now() + 3_600_000).toISOString(),
        });
      }
      case `POST /home/versions/${s.old?.id}/restore`: {
        s.live = s.old?.page ?? s.live;
        s.revision = { live: nextId(), draft: null };
        return route.fulfill({ headers: cors, status: 204 });
      }
      case `POST /themes/revisions/${THEMES[0]}/preview`:
        return json({
          url: `${protocol}//preview-1--cz.localhost:${port}/?preview_token=t`,
          expires_at: new Date(Date.now() + 3_600_000).toISOString(),
        });
      case "GET /home/versions":
        return json({ items: s.versions ?? [] });
      case "GET /ai/usage":
        return json({
          provider: "fake",
          tokens_used: 1,
          tokens_quota: 100,
          by_feature: [],
          ...s.ai,
        });
      case "POST /themes/ai-runs":
        s.askedAi = (s.askedAi ?? 0) + 1;
        return refuse(route, 409, "ai_run_active");
      case "GET /themes/revisions":
        return json({ items: [version(1, "published", true), version(2, "ready", false)] });
      case `GET /themes/revisions/${THEMES[0]}`:
      case `GET /themes/revisions/${THEMES[1]}`:
        if (s.lost === "unknown") return refuse(route, 500, "internal");
        return json({
          revision: version(2, "ready", false),
          checks: {},
          tokens: { colors: {}, fonts: {}, radius: {} },
          screenshots: [],
          lost_sections: pathname.endsWith(String(THEMES[1])) ? (s.lost ?? []) : [],
        });
      case "POST /experiments": {
        const { change } = request.postDataJSON();
        s.asked.push(request.postDataJSON());
        await s.tests?.hold;
        if (s.tests?.code) return refuse(route, s.tests.status, s.tests.code, s.tests.field);
        if (change.draft !== s.revision.draft) return refuse(route, 409, "home_draft_changed");
        s.made = homeTest(s.draft ?? s.live);
        return route.fulfill({ headers: cors, status: 201, json: s.made });
      }
      case "GET /experiments":
        return json({ items: s.made ? [s.made] : [] });
      case "GET /experiments/estimate":
        return json({ buyers: 229, days: 56, weeks: 8, fits: true });
      case `GET /experiments/${HOME_TEST}`:
        if ((await s.reading) === "lost") return refuse(route, 404, "not_found");
        return json({ experiment: s.made, readout: null, home_changed: s.liveChanged ?? false });
      case `POST /experiments/${HOME_TEST}/start`:
        if (s.liveChanged) return refuse(route, 409, "home_changed");
        s.made = { ...s.made, status: "running", started_at: WHEN };
        return route.fulfill({ headers: cors, status: 204 });
      case `POST /experiments/${HOME_TEST}/promote`:
        s.made = { ...s.made, ...WON };
        return json(s.made);
      case `GET /experiments/${TEST}`:
        return json({
          experiment: {
            id: TEST,
            name: "New look",
            version: 1,
            status: "stopped",
            created_at: WHEN,
            started_at: WHEN,
            stopped_at: WHEN,
            stop_reason: "manual",
            change: { kind: "theme", revision_id: THEMES[1], revision_number: 2 },
          },
        });
      default:
        return json({ items: [] });
    }
  });
  await page.route(/\/\/preview-\d+--/, (route) => {
    const { host, pathname } = new URL(route.request().url());
    const [s] = shops;
    const [, locale = "", path = "/"] = /^\/(cs|sk|en-GB|en)(\/.*)?$/.exec(pathname) ?? [];
    if (s?.storefront) {
      if (pathname === "/_p/look-preview.js")
        return route.fulfill({
          contentType: "text/javascript",
          body: lookPreviewScript(new URL(page.url()).origin),
        });
      if (path === "/_p/public/shop") return route.fulfill({ json: shopData(s, locale) });
      const [, kind, slug] = /^\/_p\/public\/pages\/(cms|blog)\/(.+)$/.exec(path) ?? [];
      if (kind)
        return route.fulfill({ json: shownPage(s, kind === "blog", slug ?? "", locale) ?? null });
      if (path === "/_p/public/pages/product/tricko")
        return route.fulfill({ json: { product: { id: PRODUCT } } });
      return route.fulfill({
        contentType: "text/html",
        body: s.storefront(s, locale, path),
      });
    }
    return route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><html lang="en"><title>Shop</title><h1>${host.split(".")[0]}${pathname}</h1></html>`,
    });
  });
  await page.goto(at);
  if (at === "/home-page") await expect(page.locator("#home-sections")).toBeVisible();
}

const list = (page: Page) => page.locator("#home-list");
const rows = (page: Page) => list(page).getByRole("heading", { level: 3 });
const button = (page: Page, name: string | RegExp) =>
  page.getByRole("button", { name, exact: true });
const saved = (page: Page) => page.getByTestId("save-state");
const frame = (page: Page) =>
  page.locator('iframe[title="Preview"]').contentFrame().getByRole("heading");
const SAVED = "Draft saved. Shoppers do not see it yet.";
const NOT_SHOWN = "Your theme does not show this section.";
const last = (s: Shop) => s.saves.at(-1);

test("a page is built by keyboard, and the focus and a screen reader follow", async ({ page }) => {
  const s = shop("Demo");
  await open(page, [s]);
  await expect(rows(page)).toHaveText([
    "Main banner Demo",
    "Categories Large cards",
    "Products Chosen by the shop",
    "Picked for you",
    "Blog Čtení",
  ]);
  await expect(list(page)).toContainText("Slovakia: does not show, there are no posts.");
  await expect(button(page, "Publish")).toBeDisabled();
  await expect(frame(page)).toHaveText("preview-1--cz/cs");
  expect(s.saves, "looking changes nothing").toEqual([]);

  await button(page, "Move up: Blog: Čtení").focus();
  await page.keyboard.press("Enter");
  await expect(rows(page).nth(3)).toHaveText("Blog Čtení");
  await expect(button(page, "Move up: Blog: Čtení")).toBeFocused();
  await expect(page.getByText("Blog: Čtení: now at place 4 of 5.")).toBeAttached();
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await expect(rows(page).nth(1)).toHaveText("Blog Čtení");
  await expect(button(page, "Move down: Blog: Čtení")).toBeFocused();
  await expect(saved(page)).toHaveText(SAVED);
  expect(last(s)?.sections.map((x) => x.id)).toEqual([
    "home-blog",
    "categories",
    "featured",
    "for-you",
  ]);

  await button(page, "Add section").focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("menuitem", { name: "Blog (at most 1)" })).toBeDisabled();
  const story = page.getByRole("menuitem", { name: "Text and picture (at most 4)" });
  await expect(async () => {
    await page.keyboard.press("End");
    await expect(story).toBeFocused({ timeout: 500 });
  }).toPass();
  await page.keyboard.press("Enter");
  const added = list(page).getByRole("button", { name: "Text and picture", exact: true });
  await expect(added).toBeFocused();
  await expect(added).toHaveAttribute("aria-expanded", "true");
  await page.getByRole("textbox", { name: "Heading", exact: true }).fill("Dílna");
  await expect(added).toHaveCount(0);
  const text = page.getByRole("textbox", { name: "Text", exact: true });
  await expect(text).toHaveAccessibleDescription(/at most 4 paragraphs/i);
  await text.fill("Šijeme doma.");
  await page.getByRole("checkbox", { name: "Slovakia" }).press("Space");
  await expect(page.getByRole("checkbox", { name: "Czechia" })).toBeDisabled();
  await expect(saved(page)).toHaveText(SAVED);
  expect(last(s)?.sections.at(-1)).toMatchObject({
    type: "text_picture",
    heading: { cs: "Dílna" },
    text: { cs: "Šijeme doma." },
    markets: [CZ],
  });

  await button(page, "More actions: Categories: Large cards").focus();
  await page.keyboard.press("Enter");
  await page.getByRole("menuitem", { name: "Hide" }).press("Enter");
  await expect(page.getByText("Categories: Large cards: hidden.")).toBeAttached();
  await expect(button(page, "More actions: Categories: Large cards")).toBeFocused();
  await button(page, "More actions: Products: Chosen by the shop").focus();
  await page.keyboard.press("Enter");
  await page.getByRole("menuitem", { name: "Remove" }).press("Enter");
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).press("Enter");
  await expect(button(page, "More actions: Products: Chosen by the shop")).toBeFocused();
  await page.keyboard.press("Enter");
  await page.getByRole("menuitem", { name: "Remove" }).press("Enter");
  await page.getByRole("dialog").getByRole("button", { name: "Remove" }).press("Enter");
  await expect(rows(page)).toHaveCount(5);
  await expect(
    list(page).getByRole("button", { name: "Picked for you", exact: true }),
  ).toBeFocused();
  await button(page, "Add section").press("Enter");
  await expect(page.getByRole("menuitem").first()).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(button(page, "Add section")).toBeFocused();
  await expect(page.getByText("At most 12 sections on the page.")).toBeVisible();
  await expect(saved(page)).toHaveText(SAVED);
  expect(last(s)?.sections.map((x) => [x.type, x.hidden ?? false])).toEqual([
    ["blog", false],
    ["categories", true],
    ["for_you", false],
    ["text_picture", false],
  ]);
  await expectAccessible(page, "home page editor");

  await button(page, "Publish").press("Enter");
  await expect(page.getByText("The home page is live.")).toBeVisible();
  await expect(saved(page)).toHaveText("Shoppers see all your changes.");
  expect(s.live.sections).toHaveLength(4);
  await button(page, "Add section").press("Enter");
  await expect(page.getByRole("menuitem").first()).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(button(page, "Add section")).toBeFocused();
});

test("text typed during a save is saved after it", async ({ page }) => {
  const s = shop("Demo");
  await open(page, [s]);
  await button(page, "Main banner Demo").click();
  const heading = page.getByRole("textbox", { name: "Heading", exact: true });
  let answer = () => {};
  s.hold = new Promise((done) => {
    answer = done;
  });
  await heading.fill("Zima");
  await expect.poll(() => s.saves.length).toBe(1);
  await heading.pressSequentially(" v horách");
  await page.waitForTimeout(1200);
  expect(s.saves, "one save at a time").toHaveLength(1);
  await expect(saved(page)).toHaveText("Saving…");
  answer();
  s.hold = undefined;
  await expect(saved(page)).toHaveText(SAVED);
  await expect(heading).toHaveValue("Zima v horách");
  await expect(heading).toBeFocused();
  expect(s.saves.map((x) => x.hero.title?.cs)).toEqual(["Zima", "Zima v horách"]);
});

test("a late answer and the last change stay with the shop they belong to", async ({ page }) => {
  const [first, second] = [shop("Alpha"), shop("Beta")];
  await open(page, [first, second]);
  await button(page, "Main banner Alpha").click();
  let answer = () => {};
  first.hold = new Promise((done) => {
    answer = done;
  });
  await page.getByRole("textbox", { name: "Heading", exact: true }).fill("Alpha one");
  await expect.poll(() => first.saves.length).toBe(1);
  await page.getByRole("textbox", { name: "Heading", exact: true }).fill("Alpha two");
  await button(page, /Alpha/).first().click();
  await page.getByRole("menuitem", { name: "Beta" }).click();
  await expect(page).toHaveURL(/\/$/);
  await page.goBack();
  await expect(rows(page).first()).toHaveText("Main banner Beta");
  answer();
  first.hold = undefined;
  await expect
    .poll(() => first.saves.map((x) => x.hero.title?.cs))
    .toEqual(["Alpha one", "Alpha two"]);
  expect(first.saves[1]?.revision.draft, "knows its own save").toBe(
    `0193d1f0-0000-7000-8000-${String(count - 1).padStart(12, "0")}`,
  );
  await page.waitForTimeout(1000);
  await expect(rows(page).first()).toHaveText("Main banner Beta");
  expect(second.saves).toEqual([]);
});

test("a page somebody else saved is never replaced without a word", async ({ page }) => {
  const s = shop("Demo");
  await open(page, [s]);
  const colleague = (title: string) => {
    s.draft = { ...s.live, hero: { title: { cs: title } } };
    s.revision = { ...s.revision, draft: nextId() };
    s.changedBy = "jana@lnen.example";
  };
  const notice = page.getByText("Somebody else changed the home page", { exact: true });
  await button(page, "Main banner Demo").click();
  const heading = page.getByRole("textbox", { name: "Heading", exact: true });

  colleague("Jejich");
  await heading.fill("Moje");
  await expect(notice).toBeVisible();
  await expect(page.getByText("Last changed by jana@lnen.example.")).toBeVisible();
  await expect(heading).toHaveValue("Moje");
  expect(s.draft?.hero.title?.cs).toBe("Jejich");
  await expect(button(page, "Publish")).toBeDisabled();
  await button(page, "Keep my changes").click();
  await expect(saved(page)).toHaveText(SAVED);
  expect(s.draft?.hero.title?.cs).toBe("Moje");

  colleague("Jejich 2");
  await page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));
  await expect(notice).toBeVisible();
  await expect(button(page, "Keep my changes")).toHaveCount(0);
  await button(page, "Load the saved version").click();
  await expect(heading).toHaveValue("Jejich 2");
  await expect(notice).toBeHidden();

  colleague("Jejich 3");
  await button(page, "Discard draft").click();
  await page.getByRole("dialog").getByRole("button", { name: "Discard draft" }).click();
  await expect(notice).toBeVisible();
  expect(s.draft?.hero.title?.cs, "their draft is not discarded").toBe("Jejich 3");
  await button(page, "Load the saved version").click();
  await expect(heading).toHaveValue("Jejich 3");

  s.draft = undefined;
  s.revision = { ...s.revision, draft: null };
  await heading.fill("Moje 2");
  await expect(notice).toBeVisible();
  await expect(page.getByText("The draft was discarded.", { exact: false })).toBeVisible();
  await expect(page.getByText(/Last changed by/), "nobody knows who did it").toHaveCount(0);
  await button(page, "Keep my changes").click();
  await expect(saved(page)).toHaveText(SAVED);
  expect(last(s)?.hero.title?.cs).toBe("Moje 2");
  await button(page, "Discard draft").click();
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
  await expect(button(page, "Discard draft")).toBeFocused();
  await button(page, "Discard draft").click();
  await page.getByRole("dialog").getByRole("button", { name: "Discard draft" }).click();
  await expect(heading).toHaveValue("Demo");
  await expect(saved(page)).toHaveText("Shoppers see all your changes.");

  await heading.fill("Omyl");
  await expect(saved(page)).toHaveText(SAVED);
  let answer = () => {};
  s.hold = new Promise((done) => {
    answer = done;
  });
  await button(page, "Discard draft").click();
  await page.getByRole("dialog").getByRole("button", { name: "Discard draft" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  const field = page.getByLabel("Heading", { exact: true });
  await field.focus();
  await page.keyboard.type(" a víc");
  await expect(field, "nothing can be typed into a draft that is going away").toHaveValue("Omyl");
  await page.locator("button", { hasText: "Add section" }).focus();
  await page.keyboard.press("Enter");
  await page.waitForTimeout(400);
  await expect(page.getByRole("menuitem"), "no section into it either").toHaveCount(0);
  answer();
  s.hold = undefined;
  await expect(heading).toHaveValue("Demo");
});

test("a banner text that waits for the end of a test is not left without a word", async ({
  page,
}) => {
  const s = shop("Demo");
  await open(page, [s]);
  const asks = () =>
    page.evaluate(() => {
      const leaving = new Event("beforeunload", { cancelable: true });
      window.dispatchEvent(leaving);
      return leaving.defaultPrevented;
    });
  await button(page, "Main banner Demo").click();
  await page.getByRole("textbox", { name: "Heading", exact: true }).fill("Rozepsané");
  await expect(saved(page)).toHaveText(SAVED);
  expect(await asks(), "everything is saved").toBe(false);
  s.test = { id: nextId(), name: "Banner" };
  await button(page, "Move down: Categories: Large cards").click();
  await expect(page.getByText(/they are not saved while the test runs/)).toBeVisible();
  await expect(saved(page)).toHaveText(SAVED);
  expect(await asks()).toBe(true);
  await page.getByRole("link", { name: "Orders", exact: true }).click();
  await expect(page.getByText("The last change of the home page was not saved.")).toBeVisible();
});

test("every text field takes a whole text, letter by letter, and keeps the focus", async ({
  page,
}) => {
  test.setTimeout(120_000);
  const s = shop("Demo");
  s.picture = "ready";
  const image = { asset_id: CZ, alt: {} };
  const story = { type: "text_picture", heading: { cs: "x" }, text: { cs: "x" } };
  s.live = {
    hero: { title: { cs: "Demo" }, image } as Content["hero"],
    sections: [
      { id: "categories", type: "categories", layout: "large" },
      { id: "featured", type: "products", layout: "row", source: { kind: "automatic" } },
      { id: "home-blog", type: "blog" },
      { id: "s-picture", ...story, image },
      { id: "s-plain", ...story },
    ],
  };
  await open(page, [s]);
  const fields = {
    hero: 4,
    categories: 1,
    featured: 1,
    "home-blog": 1,
    "s-picture": 5,
    "s-plain": 4,
  };
  for (const [id, count] of Object.entries(fields)) {
    const section = page.locator(`[data-section="${id}"]`);
    await section.locator("button[aria-expanded]").first().click();
    const boxes = section.getByRole("textbox");
    for (const language of ["Czech", "Slovak"]) {
      await section.getByRole("tab", { name: language }).click();
      await expect(boxes, `${id}, ${language}`).toHaveCount(count);
      for (let i = 0; i < count; i++) {
        const box = boxes.nth(i);
        const where = `${id}, ${language}, field ${i + 1}`;
        await box.fill("");
        await box.evaluate((el) => {
          el.dataset.same = "yes";
        });
        await page.keyboard.type(`Příběh ${i}`);
        await expect.soft(box, where).toHaveValue(`Příběh ${i}`);
        await expect.soft(box, where).toBeFocused();
        await expect.soft(box, where).toHaveAttribute("data-same", "yes");
      }
    }
  }
  await expect(saved(page)).toHaveText(SAVED);
  const both = (i: number) => ({ cs: `Příběh ${i}`, sk: `Příběh ${i}` });
  expect.soft(last(s)?.hero).toEqual({
    title: both(0),
    subtitle: both(1),
    cta: both(2),
    image: { asset_id: CZ, alt: both(3) },
  });
  expect.soft(last(s)?.sections).toMatchObject([
    { heading: both(0) },
    { heading: both(0) },
    { heading: both(0) },
    {
      heading: both(0),
      text: both(1),
      image: { asset_id: CZ, alt: both(2) },
      button: { label: both(3), href: "Příběh 4" },
    },
    { heading: both(0), text: both(1), button: { label: both(2), href: "Příběh 3" } },
  ]);
});

test("every choice in a section keeps the keyboard focus", async ({ page }) => {
  const s = shop("Demo");
  s.categories = [{ id: nextId(), name: "Tašky" }];
  s.products = [nextId(), nextId()];
  s.live.sections.push({
    id: "s-a",
    type: "text_picture",
    heading: { cs: "x" },
    text: { cs: "x" },
    image: { asset_id: CZ, alt: { cs: "x" } },
  });
  s.picture = "ready";
  await open(page, [s]);
  const keeps = async (control: Locator, key: string) => {
    await control.focus();
    await page.keyboard.press(key);
    await page.waitForTimeout(100);
    await expect.soft(control).toBeFocused();
  };
  const products = page.locator('[data-section="featured"]');
  await products.locator("button[aria-expanded]").first().click();
  await products.getByRole("radio", { name: "Row" }).focus();
  await page.keyboard.press("ArrowRight");
  await expect.soft(products.getByRole("radio", { name: "Grid" })).toBeFocused();
  await products.getByLabel("Which products").focus();
  await products.getByLabel("Which products").selectOption("category");
  await expect.soft(products.getByLabel("Which products")).toBeFocused();
  await products.getByLabel("Which products").selectOption("picked");
  await expect.soft(products.getByLabel("Which products")).toBeFocused();
  await keeps(products.getByRole("checkbox", { name: "Product 1" }), "Space");
  await keeps(products.getByRole("checkbox", { name: "Product 2" }), "Space");
  await products.getByRole("searchbox").focus();
  await page.keyboard.type("Pro");
  await expect.soft(products.getByRole("searchbox")).toHaveValue("Pro");
  await expect.soft(products.getByRole("searchbox")).toBeFocused();
  await keeps(products.getByRole("checkbox", { name: "Slovakia" }), "Space");
  const story = page.locator('[data-section="s-a"]');
  await story.locator("button[aria-expanded]").first().click();
  await story.getByRole("radio", { name: "Right" }).focus();
  await page.keyboard.press("ArrowLeft");
  await expect.soft(story.getByRole("radio", { name: "Left" })).toBeFocused();
  await keeps(story.getByRole("checkbox", { name: "Only decoration" }), "Space");
  await keeps(story.getByRole("checkbox", { name: "Slovakia" }), "Space");
  await expect(saved(page)).toHaveText(SAVED);
  expect.soft(last(s)?.sections[1]).toMatchObject({
    layout: "grid",
    source: { kind: "picked", product_ids: s.products },
    markets: [CZ],
  });
  expect.soft(last(s)?.sections.at(-1)).toMatchObject({
    image_side: "left",
    image: { decorative: true },
    markets: [CZ],
  });
});

test("leaving while the last save is under way says nothing when it arrives", async ({ page }) => {
  const s = shop("Demo");
  await open(page, [s]);
  await button(page, "Main banner Demo").click();
  let answer = () => {};
  s.hold = new Promise((done) => {
    answer = done;
  });
  await page.getByRole("textbox", { name: "Heading", exact: true }).fill("Zima");
  await expect.poll(() => s.saves.length).toBe(1);
  await page.getByRole("link", { name: "Orders", exact: true }).click();
  await expect(page).toHaveURL(/\/orders/);
  answer();
  s.hold = undefined;
  await expect.poll(() => s.draft?.hero.title?.cs).toBe("Zima");
  await page.waitForTimeout(700);
  await expect(page.getByText("The last change of the home page was not saved.")).toHaveCount(0);
});

test("categories are picked by keyboard one after the other", async ({ page }) => {
  const s = shop("Demo");
  const [shirts, bags] = [nextId(), nextId()];
  s.categories = [
    { id: shirts, name: "Trička" },
    { id: bags, name: "Tašky" },
  ];
  await open(page, [s]);
  await button(page, "Categories Large cards").click();
  for (const name of ["Tašky", "Trička"]) {
    const box = page.getByRole("checkbox", { name });
    await box.press("Space");
    await expect(box).toBeChecked();
    await expect(box).toBeFocused();
  }
  await expect(saved(page)).toHaveText(SAVED);
  expect(last(s)?.sections[0]?.category_ids, "in the order they were ticked").toEqual([
    bags,
    shirts,
  ]);
});

test("a picked category that no longer exists can be taken out", async ({ page }) => {
  const s = shop("Demo");
  s.live.sections[0] = {
    id: "categories",
    type: "categories",
    layout: "large",
    category_ids: [nextId()],
  };
  await open(page, [s]);
  await button(page, "Categories Large cards").click();
  const gone = page.getByRole("checkbox", { name: "No longer exists" });
  await expect(gone).toBeChecked();
  await gone.press("Space");
  await expect(gone).toHaveCount(0);
  await expect(saved(page)).toHaveText(SAVED);
  expect(last(s)?.sections[0]?.category_ids).toBeUndefined();
});

test("a draft older than the live page is published only after a question", async ({ page }) => {
  const s = shop("Demo");
  s.live = standard("Restored");
  s.draft = standard("Old draft");
  s.revision = { live: nextId(), draft: nextId() };
  s.madeFrom = nextId();
  await open(page, [s]);
  const title = "The page in the shop changed in the meantime";
  await expect(page.getByText(title, { exact: true })).toBeVisible();
  await button(page, "Move down: Categories: Large cards").click();
  await expect(saved(page)).toHaveText(SAVED);
  await expect(page.getByText(title, { exact: true }), "a save does not hide it").toBeVisible();
  await page.reload();
  await expect(page.getByText(title, { exact: true }), "nor does opening it again").toBeVisible();

  const question = page.getByRole("dialog", { name: title });
  await button(page, "Publish").press("Enter");
  await question.getByRole("button", { name: "Look first" }).press("Enter");
  await expect(question).toBeHidden();
  await expect(page.locator("summary", { hasText: "Earlier versions" })).toBeFocused();
  await expect(page.getByText("Nothing has been published yet.")).toBeVisible();
  expect(s.live.hero.title?.cs).toBe("Restored");

  await button(page, "Publish").press("Enter");
  await expectAccessible(page, "question before an old draft goes live");
  await question.getByRole("button", { name: "Publish anyway" }).press("Enter");
  await expect(page.getByText("The home page is live.")).toBeVisible();
  await expect(page.getByText(title, { exact: true })).toBeHidden();
  await expect(button(page, "Publish")).toBeFocused();
  expect(s.live.hero.title?.cs).toBe("Old draft");

  await button(page, "Move up: Categories: Large cards").click();
  await expect(saved(page)).toHaveText(SAVED);
  await button(page, "Publish").click();
  await expect(saved(page), "no question for a new draft").toHaveText(
    "Shoppers see all your changes.",
  );
});

test("a refusal stands at its field, and the next change is saved", async ({ page }) => {
  const s = shop("Demo");
  s.refuse = ({ sections }) => {
    const story = sections.find((x) => x.type === "text_picture");
    const text = story?.text as Record<string, string> | undefined;
    return story && !text?.sk
      ? { status: 422, code: "invalid_home", field: `${story.id}.text.sk` }
      : undefined;
  };
  await open(page, [s]);
  await button(page, "Add section").click();
  await page.getByRole("menuitem", { name: /^Text and picture/ }).click();
  await page.getByRole("textbox", { name: "Heading", exact: true }).fill("Dílna");
  await expect(saved(page)).toHaveText(
    "Not saved. Text and picture: Dílna (Slovak): Fill this in. The texts of a section need the same languages.",
  );
  await button(page, "Go to the field").click();
  await expect(page.getByRole("tab", { name: "Slovak" })).toHaveAttribute("aria-selected", "true");
  const text = page.getByRole("textbox", { name: "Text", exact: true });
  await expect(text).toBeFocused();
  await expect(text).toHaveAccessibleDescription(/Fill this in\./);
  await expect(frame(page), "the preview speaks the same language").toHaveText("preview-1--sk/sk");
  await expectAccessible(page, "a refused section");
  await text.fill("Šijeme doma.");
  await expect(saved(page)).toHaveText(SAVED);
  await expect(text).not.toHaveAccessibleDescription(/Fill this in\./);
});

test("a hero test locks the banner only", async ({ page }) => {
  const s = shop("Demo");
  await open(page, [s]);
  await button(page, "Main banner Demo").click();
  const heading = page.getByRole("textbox", { name: "Heading", exact: true });
  s.test = { id: nextId(), name: "Banner" };
  await heading.fill("Rozepsané");
  await expect(
    page.getByText("An A/B test of the banner is running", { exact: true }),
  ).toBeVisible();
  await expect(page.getByText(/they are not saved while the test runs/)).toBeVisible();
  await expect(heading).not.toBeEditable();
  await expect(heading).toHaveValue("Rozepsané");
  await button(page, "Move down: Categories: Large cards").click();
  await expect(saved(page)).toHaveText(SAVED);
  await button(page, "Publish").click();
  await expect(page.getByText("The home page is live.")).toBeVisible();
  expect(s.live.hero.title?.cs).toBe("Demo");
  expect(s.live.sections[0]?.id).toBe("featured");

  s.test = undefined;
  await page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));
  await expect(heading).toBeEditable();
  await expect(saved(page), "the text that waited is saved now").toHaveText(SAVED);
  expect(s.draft?.hero.title?.cs).toBe("Rozepsané");
});

const TEST_IT = "Test this draft";
const story = (heading: string): Section => ({
  id: "s-story",
  type: "text_picture",
  heading: { cs: heading },
  text: { cs: "Šijeme doma." },
  image_side: "right",
});
const withDraft = (draft: Content): Shop => ({
  ...shop("Demo"),
  live: { ...standard("Demo"), sections: [...standard("Demo").sections, story("Dílna")] },
  draft,
  revision: { live: null, draft: nextId() },
});
const differing = (): Content => {
  const [categories, featured, forYou, blog] = standard("Demo").sections as [
    Section,
    Section,
    Section,
    Section,
  ];
  const more: Section = { ...featured, id: "s-more", layout: "grid" };
  return {
    hero: { title: { cs: "Léto" } },
    sections: [blog, categories, more, { ...story("Naše dílna") }, { ...forYou, hidden: true }],
  };
};
const openDetails = (page: Page) => page.getByText("Details", { exact: true }).click();
const askToUse = async (page: Page) => {
  await button(page, "More actions").click();
  await page.getByRole("menuitem", { name: "Use version B for everyone" }).click();
};
const compared = (page: Page, name = "Home page") => page.getByRole("table", { name });

for (const [locale, send, table, rowsShown] of [
  [
    "en",
    TEST_IT,
    "Home page",
    [
      /^Main banner: Léto\s*changed$/,
      /^Blog: Čtení\s*moved$/,
      /^Products: Chosen by the shop \(section 4\)\s*added$/,
      /^Text and picture: Naše dílna\s*changed$/,
      /^Products: Chosen by the shop \(section 3\)\s*removed$/,
      /^Picked for you\s*removed$/,
    ],
  ],
  ["cs", "Vyzkoušet návrh v A/B testu", "Úvodní stránka", undefined],
  ["sk", "Vyskúšať návrh v A/B teste", "Úvodná stránka", undefined],
] as const)
  test(`a draft goes into a test by keyboard on a phone: ${locale}`, async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 740 });
    const s = withDraft(differing());
    const draft = s.revision.draft;
    await open(page, [s], locale);
    await tabTo(page, button(page, send));
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(new RegExp(`/experiments/${HOME_TEST}$`));
    expect(s.asked).toEqual([{ name: "home", change: { kind: "home", draft } }]);
    const rows = compared(page, table).getByRole("row");
    await expect(rows).toHaveCount(7);
    if (rowsShown) await expect(rows).toHaveText([/^Section/, ...rowsShown]);
    await expectAccessible(page, `a prepared test of the home page, ${locale}`);
    expect(await tooWide(page)).toEqual([]);
    expect(s.revision.draft, "the draft stays").toBe(draft);

    s.made = { ...s.made, status: "running", started_at: WHEN };
    await page.reload();
    await expect(page.getByRole("main").getByRole("button")).toHaveCount(1);
    expect(await tooWide(page)).toEqual([]);
  });

test("a draft that cannot be tested says why and stays", async ({ page }) => {
  const s = withDraft(standard("Demo"));
  s.tests = { status: 409, code: "nothing_to_test" };
  await open(page, [s]);
  await button(page, TEST_IT).click();
  await expect(saved(page)).toContainText("Nothing differs from what shoppers see now.");
  await expect(page).toHaveURL(/\/home-page$/);

  const picture = { asset_id: CZ, alt: {} };
  s.draft = { ...s.live, sections: [{ ...story("Dílna"), image: picture }] };
  s.tests = { status: 422, code: "home_picture_undescribed", field: "s-story.alt" };
  await page.reload();
  await button(page, TEST_IT).click();
  await button(page, "Go to the field").click();
  await expect(page.getByRole("textbox", { name: "Picture description" })).toBeFocused();
});

test("what is typed last is in the test, and a late answer leaves another page alone", async ({
  page,
}) => {
  const s = shop("Demo");
  let answer = () => {};
  s.tests = { status: 201, hold: new Promise((done) => (answer = done)) };
  await open(page, [s]);
  await expect(button(page, TEST_IT)).toHaveAttribute("aria-disabled", "true");
  await list(page)
    .getByRole("button", { name: /^Main banner/ })
    .click();
  await page.getByRole("textbox", { name: "Heading", exact: true }).fill("Na poslední chvíli");
  await button(page, TEST_IT).press("Enter");
  await expect.poll(() => s.asked.length).toBe(1);
  expect(last(s)?.hero.title).toEqual({ cs: "Na poslední chvíli" });
  await openPage(page, "Products");
  const answered = page.waitForResponse((r) => r.status() === 201);
  answer();
  await answered;
  await page.waitForTimeout(500);
  await expect(page).toHaveURL(/\/products$/);
  await expect(page.getByText("Test prepared")).toHaveCount(0);
});

test("a running test of the page locks publishing, not the draft", async ({ page }) => {
  const s = withDraft(differing());
  s.pageTest = { id: HOME_TEST, name: "home" };
  s.made = homeTest(s.live, { status: "running", started_at: WHEN });
  const one = (id: string) => ({
    id,
    number: 1,
    ...s.live,
    author_email: null,
    published_at: WHEN,
  });
  s.versions = [one(nextId()), one(nextId())];
  await open(page, [s]);
  const note = page
    .getByRole("alert")
    .filter({ hasText: "An A/B test of the home page is running" });
  await expect(note).toContainText("until the test home ends");
  for (const name of ["Publish", TEST_IT])
    await expect(button(page, name)).toHaveAttribute("aria-disabled", "true");
  await page.getByText("Earlier versions", { exact: true }).click();
  await expect(button(page, /^Put back the version/)).toHaveAttribute("aria-disabled", "true");
  await expectAccessible(page, "a home page under test", { withoutFrame: "Preview" });

  await button(page, "Move down: Blog: Čtení").click();
  await expect(saved(page)).toHaveText(SAVED);
  expect(last(s)?.sections[1]?.id).toBe("home-blog");
  await note.getByRole("link", { name: "Open the test" }).press("Enter");
  await expect(page).toHaveURL(new RegExp(`/experiments/${HOME_TEST}$`));
});

test("a start beside a page that changed leads back to the draft", async ({ page }) => {
  const s = withDraft(differing());
  s.made = homeTest(differing());
  s.liveChanged = true;
  await open(page, [s], "en", `/experiments/${HOME_TEST}`);
  const needs = page.getByRole("alert").filter({ hasText: "The live home page changed" });
  await expect(button(page, "Start the test")).toBeDisabled();
  await needs.getByRole("link", { name: "Edit the home page" }).press("Enter");
  await expect(page).toHaveURL(/\/home-page$/);
  await expect(button(page, TEST_IT)).toBeVisible();
});

for (const changed of [false, true])
  test(`the winner replaces the whole page${changed ? ", with a warning first" : ""}`, async ({
    page,
  }) => {
    const s = withDraft(differing());
    s.made = homeTest(differing(), { status: "running", started_at: WHEN });
    s.liveChanged = changed;
    await open(page, [s], "en", `/experiments/${HOME_TEST}`);
    await openDetails(page);
    await askToUse(page);
    const dialog = page.getByRole("dialog");
    await expect(dialog).toContainText("It replaces the whole home page.");
    await expect(dialog).toContainText("under Earlier versions on the page Home page");
    await expect(dialog.getByText("Publishing takes those changes back")).toHaveCount(
      changed ? 1 : 0,
    );
    await dialog.getByRole("button", { name: "Publish it for everyone" }).click();
    await expect(compared(page)).toHaveCount(0);
    await expect(page.getByText("Main banner: Léto · Blog: Čtení")).toBeVisible();
  });

test("a stopped test knows a page published or put back since", async ({ page }) => {
  const s = withDraft(differing());
  s.made = homeTest(standard("Demo"), {
    status: "stopped",
    stop_reason: "manual",
    stopped_at: WHEN,
  });
  s.old = { id: nextId(), page: standard("Starší") };
  const shown = { ...s.old.page, author_email: null, published_at: WHEN };
  s.versions = [
    { ...shown, id: nextId(), number: 2 },
    { ...shown, id: s.old.id, number: 1 },
  ];
  const warns = async (rows: number) => {
    await page.evaluate(() => history.go(-2));
    await openDetails(page);
    await expect(compared(page).getByRole("row")).toHaveCount(rows);
    await askToUse(page);
    const dialog = page.getByRole("dialog");
    await expect(dialog).toContainText("Publishing takes those changes back");
    await dialog.getByRole("button", { name: "Cancel" }).click();
  };
  await open(page, [s], "en", `/experiments/${HOME_TEST}`);
  await openDetails(page);
  await expect(compared(page).getByRole("row")).toHaveCount(2);
  await openPage(page, "Online store", "Home page");
  await button(page, "Publish").click();
  await expect(page.getByText("The home page is live.")).toBeVisible();
  s.liveChanged = true;
  await warns(7);

  await openPage(page, "Online store", "Home page");
  await page.getByText("Earlier versions", { exact: true }).click();
  await button(page, /^Put back the version/).click();
  await expect(page.getByText("The earlier version is live again.")).toBeVisible();
  await warns(2);
});

test("the question about the winner reads the test again before it can be answered", async ({
  page,
}) => {
  const s = withDraft(differing());
  s.made = homeTest(standard("Demo"), {
    status: "stopped",
    stop_reason: "manual",
    stopped_at: WHEN,
  });
  await open(page, [s], "en", `/experiments/${HOME_TEST}`);
  await openDetails(page);
  await expect(compared(page).getByRole("row")).toHaveCount(2);

  s.live = differing();
  s.liveChanged = true;
  let answer = (_?: "lost") => {};
  const held = () => {
    s.reading = new Promise((done) => (answer = done));
  };
  held();
  await askToUse(page);
  const dialog = page.getByRole("dialog");
  const yes = dialog.getByRole("button", { name: "Publish it for everyone" });
  await expect(yes).toBeDisabled();
  await expect(dialog).toContainText("Loading…");
  answer();
  await expect(yes).toBeEnabled();
  await expect(dialog).toContainText("Publishing takes those changes back");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(compared(page).getByRole("row")).toHaveCount(7);

  held();
  await askToUse(page);
  await expect(yes).toBeDisabled();
  answer("lost");
  await expect(dialog).toContainText("It could not be checked whether anything changed");
  await expect(yes).toBeHidden();
  s.reading = undefined;
  await dialog.getByRole("button", { name: "Try again" }).click();
  await expect(yes).toBeEnabled();
  await expect(dialog).toContainText("Publishing takes those changes back");
});

test("the finished check of the question about the winner is announced, the focus stays", async ({
  page,
}) => {
  const s = withDraft(differing());
  s.made = homeTest(standard("Demo"), {
    status: "stopped",
    stop_reason: "manual",
    stopped_at: WHEN,
  });
  s.liveChanged = true;
  await open(page, [s], "en", `/experiments/${HOME_TEST}`);
  await openDetails(page);
  const dialog = page.getByRole("dialog");
  const cancel = dialog.getByRole("button", { name: "Cancel" });
  await expect(compared(page)).toBeVisible();
  for (const [result, words] of [
    [undefined, "Publishing takes those changes back"],
    ["lost", "It could not be checked whether anything changed"],
  ] as const) {
    let answer = (_?: "lost") => {};
    s.reading = new Promise((done) => (answer = done));
    await askToUse(page);
    const region = await dialog.getByText("Loading…").elementHandle();
    expect(await region?.getAttribute("aria-live")).toBe("polite");
    await expect(cancel).toBeFocused();
    answer(result);
    await expect(dialog).toContainText(words);
    expect(await region?.evaluate((el) => el.isConnected && el.textContent)).toContain(words);
    await expect(cancel).toBeFocused();
    await cancel.click();
  }
});

test("the question about another kind of test does not read the test or the home page again", async ({
  page,
}) => {
  await open(page, [shop("Demo")], "en", `/experiments/${TEST}`);
  await expect(button(page, "More actions")).toBeVisible();
  await page.waitForLoadState("networkidle");
  const read: string[] = [];
  page.on("request", (r) => read.push(new URL(r.url()).pathname));
  await askToUse(page);
  const dialog = page.getByRole("dialog");
  await expect(
    dialog.getByRole("button", { name: "Publish version 2 for everyone" }),
  ).toBeEnabled();
  expect(read).not.toContain("/admin/v1/home");
  expect(read).not.toContain(`/admin/v1/experiments/${TEST}`);
});

test("a test of the page the shop already has says so", async ({ page }) => {
  const s = withDraft(differing());
  s.made = homeTest(s.live, { status: "stopped", stop_reason: "manual", stopped_at: WHEN });
  await open(page, [s], "en", `/experiments/${HOME_TEST}`);
  await openDetails(page);
  await expect(page.getByText("Both versions look the same")).toBeVisible();
});

test("a page with a picture that is still being prepared is saved once it is ready", async ({
  page,
}) => {
  const s = shop("Demo");
  s.picture = "processing";
  s.refuse = () =>
    s.picture === "ready"
      ? undefined
      : { status: 422, code: "invalid_home_image", field: "hero.image" };
  await open(page, [s]);
  await button(page, "Main banner Demo").click();
  await page.getByLabel("Choose image").selectOption({ index: 1 });
  await expect(saved(page)).toHaveText(
    "Not saved. Main banner: The picture is being prepared. It will be saved when it is ready.",
  );
  await expect(page.getByLabel("Picture description")).toHaveAttribute("maxlength", "300");
  s.picture = "ready";
  await expect(saved(page)).toHaveText(SAVED);

  s.refuse = () => {
    s.refuse = undefined;
    return { status: 422, code: "invalid_home_image", field: "hero.image" };
  };
  await page.getByRole("textbox", { name: "Heading", exact: true }).fill("Zima");
  await expect(saved(page), "ready before the page looked").toHaveText(SAVED);
  expect(s.draft?.hero.title?.cs).toBe("Zima");
});

test("the page works on a phone, and an older theme offers only the banner", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const s = shop("Demo");
  await open(page, [s]);
  await button(page, "Move down: Categories: Large cards").click();
  await expect(saved(page)).toHaveText(SAVED);
  await list(page)
    .getByRole("button", { name: "Products Chosen by the shop", exact: true })
    .click();
  await page.getByLabel("Which products").selectOption("picked");
  expect(await tooWide(page)).toEqual([]);
  await expectAccessible(page, "home page editor on a phone");

  s.supported = ["hero"];
  await page.reload();
  await expect(rows(page)).toHaveCount(5);
  await expect(list(page).getByText(NOT_SHOWN)).toHaveCount(4);
  await expect(button(page, "Add section")).toHaveCount(0);
  await expect(page.getByText("Your theme does not use sections")).toBeVisible();
  await expect(page.getByRole("link", { name: "Open the theme page" })).toHaveAttribute(
    "href",
    "/themes",
  );
  await expect(page.getByRole("textbox", { name: "Heading", exact: true })).toBeVisible();
  expect(await tooWide(page)).toEqual([]);
  await expectAccessible(page, "home page editor with an older theme on a phone");
});

test("a section the theme does not show stays in its place and can be changed", async ({
  page,
}) => {
  const s = shop("Demo");
  s.supported = TYPES.filter((type) => type !== "products" && type !== "blog");
  await open(page, [s]);
  await expect(rows(page)).toHaveText([
    "Main banner Demo",
    "Categories Large cards",
    "Products Chosen by the shop",
    "Picked for you",
    "Blog Čtení",
  ]);
  const products = list(page).locator('[data-section="featured"]');
  await expect(products).toContainText(NOT_SHOWN);
  await expect(list(page).getByText(NOT_SHOWN)).toHaveCount(2);
  await expect(list(page), "one reason is enough").not.toContainText("there are no posts");
  await expect(page.getByText("Your theme does not use sections")).toHaveCount(0);

  await button(page, "Move down: Categories: Large cards").press("Enter");
  await expect(rows(page).nth(1)).toHaveText("Products Chosen by the shop");
  await button(page, "Move down: Products: Chosen by the shop").press("Enter");
  await expect(page.getByText("Products: Chosen by the shop: now at place 3 of 5.")).toBeAttached();
  await button(page, "More actions: Products: Chosen by the shop").press("Enter");
  await page.getByRole("menuitem", { name: "Hide" }).press("Enter");
  await expect(page.getByRole("menuitem")).toHaveCount(0);
  await button(page, "More actions: Blog: Čtení").press("Enter");
  await page.getByRole("menuitem", { name: "Remove" }).press("Enter");
  await page.getByRole("dialog").getByRole("button", { name: "Remove" }).press("Enter");
  await expect(saved(page)).toHaveText(SAVED);
  expect(last(s)?.sections).toEqual([
    { id: "categories", type: "categories", layout: "large" },
    {
      id: "featured",
      type: "products",
      layout: "row",
      source: { kind: "automatic" },
      hidden: true,
    },
    { id: "for-you", type: "for_you" },
  ]);
});

test("missing translations are listed beside Publish and lead to the field", async ({ page }) => {
  const s = shop("Demo");
  s.supported = TYPES.filter((type) => type !== "blog");
  s.live.sections.push({
    id: "s-story",
    type: "text_picture",
    heading: { cs: "Dílna" },
    text: { cs: "Šijeme doma." },
  });
  s.missing = ({ hero, sections }) => {
    const story = sections.find((x) => x.id === "s-story")?.heading as Record<string, string>;
    return ["en", "sk"].flatMap((locale) => [
      ...(hero.title?.[locale] ? [] : [{ section: "hero", locale }]),
      { section: "home-blog", locale },
      ...(story[locale] ? [] : [{ section: "s-story", locale }]),
    ]);
  };
  await open(page, [s]);
  const summary = page.locator("summary", { hasText: "Missing translations" });
  await expect(summary).toHaveText("Missing translations: 4");
  await summary.press("Enter");
  await expect(page.getByText("You can publish anyway.", { exact: false })).toBeVisible();
  await expect(
    page.getByRole("button", { name: /^Blog.*: Slovak$/ }),
    "shoppers do not see that section",
  ).toHaveCount(0);
  await expectAccessible(page, "missing translations");

  await button(page, "Text and picture: Dílna: Slovak").press("Enter");
  const story = list(page).locator('[data-section="s-story"]');
  await expect(story.getByRole("tab", { name: "Slovak" })).toHaveAttribute("aria-selected", "true");
  const heading = story.getByRole("textbox", { name: "Heading", exact: true });
  await expect(heading).toBeFocused();
  await page.keyboard.type("Dielňa", { delay: 30 });
  await expect(heading).toHaveValue("Dielňa");
  await expect(button(page, "Text and picture: Dielňa: Slovak"), "out of the way").toBeHidden();
  await summary.press("Enter");
  await button(page, "Text and picture: Dielňa: Slovak").press("Enter");
  const text = story.getByRole("textbox", { name: "Text", exact: true });
  await expect(text, "then the next field without a text").toBeFocused();
  await page.keyboard.type("Šijeme doma.", { delay: 30 });
  await expect(summary).toHaveText("Missing translations: 3");
  await expect(saved(page)).toHaveText(SAVED);
  await summary.press("Enter");
  await button(page, "Main banner: Demo: English").focus();
  await Promise.all([
    page.waitForResponse((r) => r.url().endsWith("/admin/v1/home")),
    page.evaluate(() => window.dispatchEvent(new Event("visibilitychange"))),
  ]);
  await page.waitForTimeout(200);
  await expect(button(page, "Main banner: Demo: English")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(
    list(page)
      .locator('[data-section="hero"]')
      .getByRole("textbox", { name: "Heading", exact: true }),
  ).toBeFocused();

  await page.setViewportSize({ width: 390, height: 844 });
  expect(await tooWide(page)).toEqual([]);
  await expect(saved(page)).toHaveText(SAVED);
  await button(page, "Publish").press("Enter");
  await expect(page.getByText("The home page is live.")).toBeVisible();
  await expect(summary, "it stays after publishing").toHaveText("Missing translations: 3");
});

test("the history says which sections a version had", async ({ page }) => {
  const s = shop("Demo");
  const { hero, sections } = standard("Zima");
  const [tiles, products] = sections;
  const named = { ...tiles, heading: { cs: "Nabídka", en: "Offer" } };
  const by = { author_email: "jana@lnen.example", published_at: WHEN };
  s.versions = [
    { id: nextId(), number: 3, hero, sections: [], ...by },
    { id: nextId(), number: 2, hero, sections: [{ ...products, hidden: true }, named], ...by },
  ];
  await open(page, [s]);
  await expect(page.getByText(/Missing translations/)).toHaveCount(0);
  await expect(page.getByText(NOT_SHOWN)).toHaveCount(0);
  await page.locator("summary", { hasText: "Earlier versions" }).press("Enter");
  const items = page.locator("#home-history li");
  await expect(items.first()).toContainText("jana@lnen.example");
  await expect(items.first()).toContainText("Only the main banner");
  await expect(items.nth(1)).toContainText(
    "Products: Chosen by the shop (hidden) · Categories: Nabídka",
  );
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await tooWide(page)).toEqual([]);
  await expectAccessible(page, "history of the home page");
});

test("whoever puts a theme version live hears which sections it drops", async ({ page }) => {
  const s = shop("Demo");
  s.lost = [
    { id: "home-blog", type: "blog", heading: { cs: "Čtení" } },
    { id: "for-you", type: "for_you" },
  ];
  const sentence =
    "This version does not show these sections of your home page: Blog: Čtení, Picked for you.";
  const dialog = page.getByRole("dialog");
  await open(page, [s]);
  await page.goto("/themes");
  await button(page, "Publish").first().click();
  await expect(dialog).toContainText(sentence);
  await expect(dialog.getByRole("button", { name: "Publish" })).toBeEnabled();
  await expectAccessible(page, "a theme version that drops sections");
  await dialog.getByRole("button", { name: "Cancel" }).click();

  await page.goto(`/experiments/${TEST}`);
  await askToUse(page);
  await expect(dialog).toContainText(sentence);
  await dialog.getByRole("button", { name: "Cancel" }).click();

  s.lost = [];
  await page.goto("/themes");
  await button(page, "Publish").first().click();
  await expect(dialog.getByRole("button", { name: "Publish" })).toBeEnabled();
  await expect(dialog).not.toContainText("does not show these sections");
});

test("a dialog that cannot learn which sections a version drops says so", async ({ page }) => {
  const s = shop("Demo");
  s.lost = [{ id: "for-you", type: "for_you" }];
  const unknown =
    "It could not be checked whether this version shows all sections of your home page.";
  const dialog = page.getByRole("dialog");
  const theme = async () => {
    await button(page, "Publish").first().click();
    await expect(dialog.getByRole("button", { name: "Publish" })).toBeEnabled({ timeout: 15_000 });
  };
  await open(page, [s]);
  await page.goto("/themes");
  await theme();
  await expect(dialog).toContainText("Picked for you");
  await expect(dialog).not.toContainText(unknown);
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);

  s.lost = "unknown";
  await theme();
  await expect(dialog).toContainText(unknown);
  await expect(dialog, "the answer from before may be wrong now").not.toContainText(
    "Picked for you",
  );
  await dialog.getByRole("button", { name: "Cancel" }).click();

  await page.goto(`/experiments/${TEST}`);
  await askToUse(page);
  await expect(dialog).toContainText(unknown, { timeout: 15_000 });
  await expect(
    dialog.getByRole("button", { name: "Publish version 2 for everyone" }),
  ).toBeEnabled();
});

const PRODUCT = "0193d1f0-0000-7000-8000-0000000000f1";
const link = (label: string, url: string, children: Entry[] = []): Entry => ({
  label_i18n: { cs: label },
  link: { type: "url", url },
  children,
});
const MENUS = {
  main: [link("Trika", "/c/trika")],
  footer: [link("Doprava", "/pages/doprava")],
};
const shopData = (s: Shop, l: string) => {
  const view = (e: Entry): object => ({
    label: e.label_i18n[l] ?? Object.values(e.label_i18n)[0],
    href: `/${l}${e.link.url}`,
    children: (e.children ?? []).map(view),
  });
  const { main = [], footer = [] } = s.menus ?? MENUS;
  return {
    name: s.name,
    menus: { main: main.slice(s.hiddenEntries ?? 0).map(view), footer: footer.map(view) },
  };
};
const shownPage = (s: Shop, blog: boolean, slug: string, l: string) => {
  const known = (s.pages ?? []).filter(
    (p) => p.status !== "draft" && (p.kind === "blog_post") === blog,
  );
  const at = (locale?: string) =>
    known.find((p) =>
      p.translations.some((tr) => tr.slug === slug && (!locale || tr.locale === locale)),
    );
  const texts = (at(l) ?? at())?.translations;
  return texts?.find((tr) => tr.locale === l) ?? texts?.[0];
};
const PICTURE = `<img alt="" width="80" height="60" src="data:image/gif;base64,R0lGODlhAQABAAAAACwAAAAAAQABAAA=">`;

const conversionThemeMarkup = (s: Shop, l: string, path: string) => {
  const page = s.draft ?? s.live;
  const { menus } = shopData(s, l) as {
    menus: Record<
      string,
      { label: string; href: string; children: { label: string; href: string }[] }[]
    >;
  };
  const items = (menu: string, children = false) =>
    (menus[menu] ?? [])
      .map(
        (m) =>
          `<li><a href="${m.href}">${m.label}</a>${children ? `<ul>${m.children.map((c) => `<li><a href="${c.href}">${c.label}</a></li>`).join("")}</ul>` : ""}</li>`,
      )
      .join("");
  const [, kind, slug = ""] = /^\/(pages|blog)\/(.+)$/.exec(path) ?? [];
  const text = kind && shownPage(s, kind === "blog", slug, l);
  const block = (b: Record<string, unknown>) =>
    ({
      heading: `<h2>${b.text}</h2>`,
      rich_text: `<div>${b.html}</div>`,
      image: `<figure>${PICTURE}</figure>`,
      button: `<p><a href="/${l}${b.href}">${b.label}</a></p>`,
    })[String(b.type)] ?? "";
  const article =
    text &&
    `<article><nav><ol><li><a href="/${l}">Domů</a></li></ol></nav><h1>${text.title}</h1>
      ${kind === "blog" ? PICTURE : ""}<div>${text.blocks.map((b) => block(b as Record<string, unknown>)).join("")}</div></article>`;
  const texts = (s: object, field: string) =>
    (s as Record<string, Record<string, string> | undefined>)[field]?.[l] ?? "";
  const card = `<article>${PICTURE}<h3><a href="/${l}/p/tricko">Tričko</a></h3><p>390 Kč</p></article>`;
  const section = (s: Section) => {
    const heading = `<h2 id="${s.id}-title">${texts(s, "heading") || s.type}</h2>`;
    if (s.type === "categories")
      return `<section id="${s.id}">${heading}<nav><ul><li><a href="/${l}/c/trika">${PICTURE}<span>Tile</span></a></li></ul></nav></section>`;
    if (s.type === "products")
      return `<section id="${s.id}">${heading}<ul><li>${card}</li><li><article>${PICTURE}<h3><a href="/${l}/p/mikina">Mikina</a></h3><p>890 Kč</p></article></li></ul></section>`;
    if (s.type === "blog")
      return `<section id="${s.id}">${heading}<article>${PICTURE}<h3><a href="/${l}/blog/mikiny">Mikiny</a></h3></article></section>`;
    if (s.type === "text_picture")
      return `<section id="${s.id}">${PICTURE}<div>${heading}<p>${texts(s, "text")}</p><a href="/${l}/p/tricko">${texts((s.button as object) ?? {}, "label")}</a></div></section>`;
    return `<section aria-labelledby="for-you"><h2 id="for-you">Pro vás</h2></section>`;
  };
  const home = `<section>
    <h1>${texts(page.hero, "title") || "Vítejte"}</h1><p>${texts(page.hero, "subtitle") || "Podtitul"}</p>
    <a href="/${l}/c/trika">${texts(page.hero, "cta") || "Prohlédnout"}</a> <a href="#featured">Nejprodávanější</a>
    <div>${PICTURE}</div></section>${page.sections.map(section).join("")}`;
  const plain = `<article><h1>Page ${path}</h1><div><p>Šijeme doma.</p>
    <ul><li><a href="/${l}/p/tricko">Tričko v textu</a></li></ul></div></article>`;
  return `<!doctype html><html lang="${l}"><head><meta charset="utf-8"><title>Shop</title>
    <script src="/_p/look-preview.js" async></script></head><body>
    <a href="#main">Skip</a>
    <header><button type="button" popovertarget="drawer">Menu</button> <a href="/${l}">${s.name}</a>
      <nav><ul>${items("main")}</ul></nav>
      <a href="/${l}/search">Hledat</a> <a href="https://ucet.example/">Účet</a></header>
    <nav id="drawer" popover><ul>${items("main", true)}</ul><ul>${items("footer")}</ul></nav>
    <div><ul><li>Vrácení do 30 dnů</li></ul></div>
    <main id="main">${path === "/" ? home : article || (path.startsWith("/pages/") ? plain : `<h1>Page ${path}</h1>${card}`)}</main>
    <footer><p>${s.name}</p><ul>${items("footer")}</ul><button type="button">Cookies</button> <a href="#">Back to top</a> <a href="/${l}/pages/podminky">Podmínky</a> <a href="/en">English</a></footer>
    <div><p>Cookies?</p><button type="button" onclick="this.parentElement.remove()">Rozumím</button></div>
  </body></html>`;
};

const STORY: Section = {
  id: "s-story",
  type: "text_picture",
  heading: { cs: "Dílna" },
  text: { cs: "Šijeme doma." },
  button: { label: { cs: "O nás" }, href: "/pages/o-nas" },
};
const shopWithTheme = () => {
  const s = shop("Demo");
  s.live = {
    hero: { title: { cs: "Léto" }, subtitle: { cs: "Lehké bundy" }, cta: { cs: "Nakoupit" } },
    sections: [
      { id: "categories", type: "categories", layout: "small", heading: { cs: "Oddělení" } },
      { id: "featured", type: "products", layout: "row", source: { kind: "automatic" } },
      { id: "for-you", type: "for_you" },
      { id: "home-blog", type: "blog", heading: { cs: "Čtení" } },
      STORY,
    ],
  } as Content;
  s.categories = [{ id: "trika", name: "Trika" }];
  s.storefront = conversionThemeMarkup;
  s.menus = structuredClone(MENUS);
  return s;
};
const settled = (page: Page) => page.evaluate(() => new Promise((done) => setTimeout(done, 300)));
const speakIn = async (page: Page, ...locales: string[]) => {
  await page.route("**/admin/v1/markets", (route) =>
    route.fulfill({
      headers: { "access-control-allow-origin": "*", "access-control-allow-headers": "*" },
      json: {
        items: [{ id: CZ, name: "Czechia", is_default: true, default_locale: locales[0], locales }],
      },
    }),
  );
  await page.reload();
};
const inFrame = (page: Page) => page.locator('iframe[title="Preview"]').contentFrame();
const editable = async (page: Page) => {
  await expect(inFrame(page).locator("[data-edit-mark]")).toBeAttached();
};
const field = (page: Page, section: string, name: string) =>
  page.locator(`[data-section="${section}"] [data-field="${name}"] :is(input, textarea, select)`);

test("a click in the preview opens the field of what was clicked", async ({ page }) => {
  const s = shopWithTheme();
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  const mark = shown.locator("[data-edit-mark]");
  await expect(mark).toBeHidden();
  await shown.getByRole("heading", { name: "Léto" }).hover();
  await expect(mark, "what can be edited gets a frame").toBeVisible();

  const story = shown.locator("#s-story");
  const banner = shown.locator("section").first();
  const places: [Locator, string, string][] = [
    [shown.getByRole("heading", { name: "Léto" }), "hero", "title"],
    [shown.getByText("Lehké bundy"), "hero", "subtitle"],
    [shown.getByRole("link", { name: "Nakoupit" }), "hero", "cta"],
    [banner.locator("img"), "hero", "image"],
    [shown.getByRole("heading", { name: "Oddělení" }), "categories", "heading"],
    [shown.getByText("Tile"), "categories", "category_ids"],
    [shown.locator("#categories img"), "categories", "category_ids"],
    [shown.getByRole("heading", { name: "Čtení" }), "home-blog", "heading"],
    [banner.getByRole("link", { name: "Nejprodávanější" }), "featured", "heading"],
    [story.getByRole("heading"), "s-story", "heading"],
    [story.getByText("Šijeme doma."), "s-story", "text"],
    [story.getByRole("link"), "s-story", "label"],
    [story.locator("img"), "s-story", "image"],
  ];
  for (const [clicked, section, name] of places) {
    await clicked.click();
    await expect(field(page, section, name).first(), `${section}.${name}`).toBeFocused();
  }
  await shown.getByRole("heading", { name: "Léto" }).click({ position: { x: 300, y: 5 } });
  await expect(field(page, "hero", "title")).toBeFocused();
  expect(s.saves, "looking for a field changes nothing").toEqual([]);
});

test("the mark stays on what is under the mouse while the preview scrolls", async ({ page }) => {
  await open(page, [shopWithTheme()]);
  await editable(page);
  const shown = inFrame(page);
  await shown.locator("body").evaluate((body) => {
    body.style.minHeight = "5000px";
  });
  const picture = shown.locator("section").first().locator("img");
  const mark = shown.locator("[data-edit-mark]");
  await picture.hover();
  await expect(mark).toBeVisible();
  await page.mouse.wheel(0, 10);
  await expect.poll(() => shown.locator("html").evaluate(() => scrollY)).toBeGreaterThan(0);
  await expect(mark).toBeVisible();
  const top = async (at: Locator) => (await at.boundingBox())?.y ?? 0;
  await expect.poll(async () => Math.abs((await top(mark)) - (await top(picture)))).toBeLessThan(2);
});

test("what has its own page takes one more press, and nothing in the frame opens it", async ({
  page,
}) => {
  await open(page, [shopWithTheme()]);
  await editable(page);
  const shown = inFrame(page);
  const footer = shown.locator("footer");
  const product = [
    "This belongs to a product.",
    "Open the product",
    `/products/${PRODUCT}`,
  ] as const;
  const none = ["There is no field for this here", "Ask AI to change this", "/themes"];
  const places: [Locator, readonly string[]][] = [
    [shown.locator("#featured img").first(), product],
    [shown.getByRole("link", { name: "Tričko" }), product],
    [shown.getByText("390 Kč"), product],
    [shown.getByRole("heading", { name: "Pro vás" }), none],
    [footer.getByRole("button", { name: "Cookies" }), none],
    [shown.locator("#featured img").first(), product],
    [footer.getByRole("link", { name: "Back to top" }), none],
    [shown.locator("#featured img").first(), product],
    [shown.getByText("Vrácení do 30 dnů"), none],
  ];
  const notice = page.getByTestId("pointed");
  for (const [clicked, [text = "", action = "", to = ""]] of places) {
    await clicked.click();
    await expect(notice).toContainText(text);
    const link = notice.getByRole("link", { name: action });
    await expect(link).toHaveAttribute("href", to);
    await expect(link).toBeFocused();
    await expect(page).toHaveURL(/\/home-page$/);
  }
  await shown.getByRole("button", { name: "Menu" }).click();
  await expect(shown.locator("#drawer"), "the menu of the theme still opens").toBeVisible();
  await page.keyboard.press("Escape");
  await shown.getByRole("button", { name: "Rozumím" }).click();
  await expect(shown.getByText("Cookies?"), "its other buttons still work").toHaveCount(0);
  await shown.getByRole("heading", { name: "Léto" }).click();
  await expect(notice).toHaveCount(0);
  await shown.locator("#featured img").first().click();
  await notice.getByRole("link").press("Enter");
  await expect(page).toHaveURL(new RegExp(PRODUCT));
});

test("typing shows in the preview before anything is saved, and as text", async ({ page }) => {
  const s = shopWithTheme();
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  const title = shown.getByRole("heading", { level: 1 });
  let release = () => {};
  await title.click();
  s.hold = new Promise((done) => {
    release = done;
  });
  await expect(page.getByTestId("preview-state")).toContainText("This is what shoppers see now.");
  await field(page, "hero", "title").fill("<b>Zima</b>");
  await expect(page.getByTestId("preview-state")).toContainText("Your changes, not published yet.");
  await expect(title).toHaveText("<b>Zima</b>");
  await expect(title.locator("b")).toHaveCount(0);
  await field(page, "hero", "title").fill("");
  await expect(title, "an empty field waits for the text of the shop").toHaveText("<b>Zima</b>");
  await field(page, "hero", "title").fill("x".repeat(81));
  await expect(title, "a text over the limit is not shown").toHaveText("<b>Zima</b>");
  await field(page, "hero", "title").fill("Zima");
  await field(page, "hero", "subtitle").fill("Teplé bundy");
  await field(page, "hero", "cta").fill("Vybrat");
  await shown.locator("#s-story h2").click();
  await field(page, "s-story", "heading").fill("Ateliér");
  await field(page, "s-story", "label").fill("Víc");
  await expect(title).toHaveText("Zima");
  await expect(shown.getByText("Teplé bundy")).toBeVisible();
  await expect(shown.getByRole("link", { name: "Vybrat" })).toBeVisible();
  await expect(shown.locator("#s-story h2")).toHaveText("Ateliér");
  await expect(shown.locator("#s-story").getByRole("link")).toHaveText("Víc");
  expect(s.draft, "the server has none of it yet").toBeUndefined();
  release();
  s.hold = undefined;
  await expect(saved(page)).toHaveText(SAVED);
  await expect.poll(() => last(s)?.hero.title).toEqual({ cs: "Zima" });
  await expect(title).toHaveText("Zima");
});

test("a text put back to the saved one shows again", async ({ page }) => {
  const s = shopWithTheme();
  await open(page, [s]);
  await editable(page);
  const title = inFrame(page).getByRole("heading", { level: 1 });
  let release = () => {};
  await title.click();
  s.hold = new Promise((done) => {
    release = done;
  });
  await field(page, "hero", "title").fill("Zima");
  await expect(title).toHaveText("Zima");
  await field(page, "hero", "title").fill("Léto");
  await expect(title).toHaveText("Léto");
  expect(s.draft, "nothing was saved in between").toBeUndefined();
  release();
});

test("a click in the old picture opens its own language, not the one just chosen", async ({
  page,
}) => {
  const s = shopWithTheme();
  s.live.hero.title = { cs: "Léto", sk: "Leto" };
  await open(page, [s]);
  await editable(page);
  const title = inFrame(page).getByRole("heading", { level: 1 });
  let release = () => {};
  const held = new Promise<void>((done) => {
    release = done;
  });
  await page.route("**/admin/v1/home/preview", async (route) => {
    await held;
    await route.fallback();
  });
  await button(page, "Main banner Léto").click();
  await page.getByLabel("Market", { exact: true }).selectOption({ label: "Slovakia" });
  await page.locator('[data-section="hero"]').getByRole("tab", { name: "Slovak" }).click();
  await field(page, "hero", "title").fill("Zima");
  await settled(page);
  await expect(title, "a Slovak text is not shown in a Czech picture").toHaveText("Léto");
  await title.click();
  await expect(field(page, "hero", "title")).toBeFocused();
  await expect(field(page, "hero", "title")).toHaveValue("Léto");
  release();
  await expect.poll(() => last(s)?.hero.title).toEqual({ cs: "Léto", sk: "Zima" });
});

test("a page of another language opened in Browse edits that language", async ({ page }) => {
  const s = shopWithTheme();
  s.live.hero.title = { cs: "Léto", en: "Summer" };
  await open(page, [s]);
  await speakIn(page, "cs", "en");
  await editable(page);
  const title = inFrame(page).getByRole("heading", { level: 1 });
  let release = () => {};
  s.hold = new Promise((done) => {
    release = done;
  });
  await button(page, "Main banner Léto").click();
  await page.getByText("Browse", { exact: true }).click();
  await inFrame(page).getByRole("link", { name: "English" }).click();
  await expect(title).toHaveText("Summer");
  await page.getByText("Edit", { exact: true }).click();
  await editable(page);
  await field(page, "hero", "title").fill("Zima");
  await settled(page);
  await expect(title, "a Czech text is not shown on the English page").toHaveText("Summer");
  await field(page, "hero", "title").fill("Léto");

  await title.click();
  await expect(field(page, "hero", "title")).toBeFocused();
  await expect(field(page, "hero", "title")).toHaveValue("Summer");
  await field(page, "hero", "title").fill("Winter");
  await expect(title).toHaveText("Winter");
  release();
  s.hold = undefined;
  await expect.poll(() => last(s)?.hero.title).toEqual({ cs: "Léto", en: "Winter" });
});

test("a language the market does not offer has no field", async ({ page }) => {
  await open(page, [shopWithTheme()]);
  await editable(page);
  await page.getByText("Browse", { exact: true }).click();
  await inFrame(page).getByRole("link", { name: "English" }).click();
  await expect.poll(() => inFrame(page).locator("html").getAttribute("lang")).toBe("en");
  await page.getByText("Edit", { exact: true }).click();
  await editable(page);
  await inFrame(page).getByRole("heading", { level: 1 }).click();
  await expect(page.getByTestId("pointed")).toContainText("There is no field for this here");
});

test("a language with a region works like the others", async ({ page }) => {
  const s = shopWithTheme();
  s.live.hero.title = { cs: "Léto", "en-GB": "Summer" };
  await open(page, [s]);
  await speakIn(page, "cs", "en-GB");
  await page.getByRole("combobox", { name: "Language", exact: true }).selectOption("en-GB");
  const title = inFrame(page).getByRole("heading", { level: 1 });
  await expect(title).toHaveText("Summer");
  await editable(page);
  await title.click();
  await expect(field(page, "hero", "title")).toBeFocused();
  await expect(field(page, "hero", "title")).toHaveValue("Summer");
  await field(page, "hero", "title").fill("Winter");
  await expect(title).toHaveText("Winter");
  await inFrame(page).locator("header").getByRole("link", { name: "Trika" }).click();
  await expect(page.getByRole("dialog", { name: "Edit entry" })).toBeVisible();
});

test("of two products clicked quickly the last one counts", async ({ page }) => {
  await open(page, [shopWithTheme()]);
  await editable(page);
  const answers: Record<string, () => void> = {};
  const second = PRODUCT.replace("f1", "f2");
  await page.route("**/_p/public/pages/product/*", async (route) => {
    const slug = route.request().url().split("/").at(-1) ?? "";
    await new Promise<void>((done) => {
      answers[slug] = done;
    });
    await route.fulfill({ json: { product: { id: slug === "mikina" ? second : PRODUCT } } });
  });
  const shown = inFrame(page);
  await shown.getByRole("link", { name: "Tričko" }).click();
  await shown.getByRole("link", { name: "Mikina" }).click();
  await expect.poll(() => Object.keys(answers)).toEqual(["tricko", "mikina"]);
  answers.tricko?.();
  await page.evaluate(() => new Promise((done) => setTimeout(done, 300)));
  answers.mikina?.();
  const link = page.getByTestId("pointed").getByRole("link");
  await expect(link).toHaveAttribute("href", `/products/${second}`);
});

test("Browse gives the shop back, Edit holds its links", async ({ page }) => {
  await open(page, [shopWithTheme()]);
  await editable(page);
  const shown = inFrame(page);
  const heading = shown.getByRole("heading", { level: 1 });
  const link = shown.locator("header").getByRole("link", { name: "Trika" });
  await expect(page.getByRole("radio", { name: "Edit" })).toBeChecked();
  await link.click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(heading).toHaveText("Léto");

  await page.getByText("Browse", { exact: true }).click();
  await expect(page.getByTestId("pointed")).toHaveCount(0);
  await link.hover();
  await expect(shown.locator("[data-edit-mark]")).toBeHidden();
  await link.click();
  await expect(heading).toHaveText("Page /c/trika");
  await page.getByText("Edit", { exact: true }).click();
  await editable(page);
  await heading.click();
  await expect(page.getByTestId("pointed").getByRole("link")).toHaveAttribute(
    "href",
    "/categories",
  );
  await shown.getByRole("link", { name: "Tričko" }).click();
  await expect(page.getByTestId("pointed").getByRole("link")).toHaveAttribute(
    "href",
    `/products/${PRODUCT}`,
  );
});

test("a page that links to one product is still a page", async ({ page }) => {
  await open(page, [shopWithTheme()]);
  await editable(page);
  const main = inFrame(page).locator("main");
  await page.getByText("Browse", { exact: true }).click();
  await inFrame(page).getByRole("link", { name: "Podmínky" }).click();
  await expect(main.getByRole("heading", { level: 1 })).toHaveText("Page /pages/podminky");
  await page.getByText("Edit", { exact: true }).click();
  await editable(page);
  for (const clicked of [
    main.getByText("Šijeme doma."),
    main.getByText("Tričko v textu"),
    main.getByRole("heading", { level: 1 }),
  ]) {
    await clicked.click();
    await expect(page.locator("#home-beside")).toContainText("This belongs to a page.");
    await button(page, "Back to the sections").click();
  }
});

test("a message can only point, and only after a click in the frame", async ({ page }) => {
  const s = shopWithTheme();
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  const forge = (...places: unknown[]) =>
    shown.locator("body").evaluate((_, all) => {
      for (const place of all) parent.postMessage({ type: "edit-place", place }, "*");
    }, places);
  const notice = page.getByTestId("pointed");
  const settled = () => page.evaluate(() => new Promise((done) => setTimeout(done, 300)));

  await button(page, "Main banner Léto").click();
  const typing = field(page, "hero", "title");
  await typing.fill("Rozepsané");
  await forge(...Array(50).fill({ kind: "section", id: "s-story", part: "text" }));
  await forge({ kind: "theme" });
  await page.evaluate(() => {
    const place = { kind: "theme" };
    window.postMessage({ type: "edit-place", place }, "*");
  });
  await settled();
  await expect(typing, "the frame cannot take the keyboard away").toBeFocused();
  await expect(typing).toHaveValue("Rozepsané");
  await expect(notice).toHaveCount(0);

  await shown.locator("footer").click();
  await expect(notice).toBeVisible();
  await page.locator('iframe[title="Preview"]').focus();
  const text = (await notice.textContent()) ?? "";
  await forge(
    null,
    "theme",
    {},
    { kind: "orders" },
    { kind: "toString" },
    { kind: "product", id: "../orders" },
    { kind: "product", id: "https://evil.example" },
    { kind: "section", id: '"]', part: "text" },
  );
  await settled();
  await expect(notice).toHaveText(text);
  await expect(page).toHaveURL(/\/home-page$/);

  await shown.locator("body").evaluate(() => {
    for (const data of [
      { type: "edit-mode", on: false },
      { type: "edit-text", texts: [{ id: "hero", part: "heading", text: "Forged" }] },
    ])
      window.postMessage(data, "*");
  });
  await settled();
  await expect(shown.getByRole("heading", { level: 1 })).not.toHaveText("Forged");
  await shown.locator("footer").click();
  await expect(notice.getByRole("link"), "still editing").toBeFocused();
});

test("a block of an older theme with the id of a section is not taken for it", async ({ page }) => {
  const s = shopWithTheme();
  s.supported = ["hero"];
  await open(page, [s]);
  await editable(page);
  await inFrame(page).locator("#s-story h2").click();
  await expect(page.getByTestId("pointed")).toContainText("There is no field for this here");
  await inFrame(page).getByRole("heading", { level: 1 }).click();
  await expect(field(page, "hero", "title")).toBeFocused();
});

for (const [locale, edit, back] of [
  ["en", "Edit", "Back to the preview"],
  ["cs", "Upravit", "Zpět na náhled"],
  ["sk", "Upraviť", "Späť na náhľad"],
] as const)
  test(`the preview works by keyboard and by a tap on a phone (${locale})`, async ({ browser }) => {
    const context = await browser.newContext({
      viewport: { width: 390, height: 844 },
      hasTouch: true,
      isMobile: true,
    });
    const page = await context.newPage();
    const s = shopWithTheme();
    await open(page, [s], locale);
    await expect(page.locator("html")).toHaveAttribute("lang", locale);
    const shown = page.locator("iframe").contentFrame();
    await expect(shown.locator("[data-edit-mark]")).toBeAttached();
    await expect(page.getByRole("radio", { name: edit, exact: true })).toBeChecked();
    await shown.getByRole("heading", { level: 1 }).tap();
    await expect(field(page, "hero", "title")).toBeFocused();
    await expect(field(page, "hero", "title")).toBeInViewport();
    await page.getByRole("button", { name: back }).tap();
    await expect(page.locator("#home-preview")).toBeFocused();

    await shown.getByRole("link", { name: "Nakoupit" }).focus();
    await expect(shown.locator("[data-edit-mark]")).toBeVisible();
    await page.keyboard.press("Enter");
    await expect(field(page, "hero", "cta")).toBeFocused();
    await shown.locator("#featured img").first().tap();
    await expect(page.getByTestId("pointed").getByRole("link")).toBeFocused();
    expect(await tooWide(page)).toEqual([]);
    const title = await page.locator("iframe").getAttribute("title");
    await expectAccessible(page, `preview with a notice (${locale})`, {
      withoutFrame: title ?? "",
    });
    await context.close();
  });

const ABOUT = "0193d1f0-0000-7000-8000-0000000000a1";
const POST = "0193d1f0-0000-7000-8000-0000000000a2";
const shopWithPages = () => {
  const s = shopWithTheme();
  s.puts = [];
  s.menus = {
    main: [
      link("Trika", "/c/trika", [link("Krátká", "/c/kratka"), link("Vše", "/c/trika")]),
      link("O nás", "/pages/o-nas"),
    ],
    footer: [link("Doprava", "/c/doprava"), link("Kontakt", "/c/kontakt")],
  };
  s.pages = [
    {
      id: ABOUT,
      kind: "legal",
      translations: [
        {
          locale: "cs",
          title: "O nás",
          slug: "o-nas",
          blocks: [
            { type: "heading", level: 2, text: "Kdo jsme" },
            {
              type: "rich_text",
              html: '<p>Jedna</p><p>Dvě</p><p>Tři</p><p>Čtyři</p><ul><li><a href="/cs/p/tricko">Tričko v textu</a></li></ul>',
            },
            { type: "image", asset_id: CZ, alt: "", caption: "" },
            { type: "button", label: "Napište nám", href: "/pages/kontakt" },
          ],
        },
      ],
    },
    {
      id: POST,
      kind: "blog_post",
      translations: [
        {
          locale: "cs",
          title: "Mikiny",
          slug: "mikiny",
          blocks: [{ type: "heading", level: 2, text: "Proč" }],
        },
      ],
    },
  ];
  return s;
};
const beside = (page: Page) => page.locator("#home-beside");
const besideTitle = (page: Page, name: string) =>
  beside(page).getByRole("heading", { name, level: 2, exact: true }).first();
const browseTo = async (page: Page, what: Locator, heading: string) => {
  await page.getByText("Browse", { exact: true }).click();
  await what.click();
  await expect(inFrame(page).getByRole("heading", { level: 1 })).toHaveText(heading);
  await page.getByText("Edit", { exact: true }).click();
  await editable(page);
};
const title = (page: Page) => beside(page).getByRole("textbox", { name: "Title", exact: true });

test("the name of the shop is changed beside the preview, and the sections wait", async ({
  page,
}) => {
  const s = shopWithPages();
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  await shown.getByRole("heading", { level: 1 }).click();
  await field(page, "hero", "title").fill("Zima");
  await shown.locator("header").getByRole("link", { name: "Demo" }).click();
  await expect(besideTitle(page, "Name and logo")).toBeVisible();
  const name = beside(page).getByRole("textbox", { name: "Shop name" });
  await expect(name).toBeFocused();
  await expect(list(page)).toBeHidden();
  await name.fill("Kočka");
  await beside(page).getByRole("button", { name: "Save", exact: true }).click();
  await expect(shown.locator("header").getByRole("link", { name: "Kočka" })).toBeVisible();
  expect(s.puts?.filter((x) => x.startsWith("/brand"))).toEqual(["/brand/name"]);
  await button(page, "Back to the sections").click();
  await expect(beside(page)).toHaveCount(0);
  await expect(field(page, "hero", "title")).toHaveValue("Zima");
  await expect.poll(() => last(s)?.hero.title).toEqual({ cs: "Zima" });
});

test("a menu entry opens at that entry, or only the menu when it is not certain", async ({
  page,
}) => {
  const s = shopWithPages();
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  const dialog = page.getByRole("dialog", { name: "Edit entry" });
  const named = dialog.getByRole("textbox", { name: /Czech/ });
  const header = shown.locator("header");
  for (const [clicked, menu, label] of [
    [header.getByRole("link", { name: "O nás" }), "Header", "O nás"],
    [shown.locator("footer").getByRole("link", { name: "Kontakt" }), "Footer", "Kontakt"],
    [header.getByRole("link", { name: "Trika" }), "Header", "Trika"],
  ] as const) {
    await clicked.click();
    await expect(named, label).toHaveValue(label);
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(beside(page).getByRole("tab", { name: menu })).toHaveAttribute(
      "aria-selected",
      "true",
    );
  }
  for (const label of ["Krátká", "Vše"]) {
    const drawer = shown.locator("#drawer");
    if (!(await drawer.isVisible())) await shown.getByRole("button", { name: "Menu" }).click();
    await drawer.getByRole("link", { name: label }).click();
    await expect(named, label).toHaveValue(label);
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
  }

  await header.getByRole("link", { name: "O nás" }).click();
  await named.fill("Kdo jsme");
  await dialog.getByRole("button", { name: "Done" }).click();
  await header.getByRole("link", { name: "Trika" }).click();
  await expect(besideTitle(page, "Menus")).toBeVisible();
  await settled(page);
  await expect(dialog, "the order may differ from the picture").toHaveCount(0);
  await beside(page).getByRole("button", { name: "Save", exact: true }).click();
  await expect(header.getByRole("link", { name: "Kdo jsme" })).toBeVisible();
  expect(s.puts).toEqual(["/menus/main"]);

  s.hiddenEntries = 1;
  await page.reload();
  await editable(page);
  await header.getByRole("link", { name: "Kdo jsme" }).click();
  await expect(beside(page).getByRole("tab", { name: "Header" })).toBeVisible();
  await settled(page);
  await expect(dialog, "the shop shows fewer entries than the menu has").toHaveCount(0);
});

test("a page opens at the title or block that was clicked", async ({ page }) => {
  const s = shopWithPages();
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  const main = shown.locator("main");
  await browseTo(page, shown.locator("header").getByRole("link", { name: "O nás" }), "O nás");
  await main.getByRole("heading", { level: 1 }).click();
  await expect(title(page)).toBeFocused();
  await title(page).fill("Kdo <b>jsme</b>");
  await expect(main.getByRole("heading", { level: 1 }), "at once").toHaveText("Kdo <b>jsme</b>");
  const block = (i: number) => beside(page).locator(`[data-block="${i}"]`);
  for (const [clicked, i] of [
    [main.locator("img"), 2],
    [main.getByText("Tři"), 1],
    [main.getByRole("heading", { level: 2 }), 0],
    [main.getByText("Tričko v textu"), 1],
    [main.getByRole("link", { name: "Napište nám" }), 3],
    [main.getByRole("heading", { level: 2 }), 0],
  ] as const) {
    await clicked.click();
    await expect(block(i).locator(":focus"), `block ${i}`).toHaveCount(1);
  }
  await expect(title(page), "the same page keeps what was typed").toHaveValue("Kdo <b>jsme</b>");
  await title(page).fill("Naše dílna");
  await block(0).getByRole("textbox").fill("Od roku 1990");
  await beside(page).locator("button[type=submit]").click();
  await expect(main.getByRole("heading", { level: 2 })).toHaveText("Od roku 1990");
  await expect(main.getByRole("heading", { level: 1 })).toHaveText("Naše dílna");
  expect(s.puts).toEqual([`/pages/${ABOUT}`]);

  await block(0).getByRole("button", { name: "Move down: 1" }).click();
  await main.getByRole("heading", { level: 2 }).click();
  await settled(page);
  await expect(beside(page).locator("[data-block] :focus"), "blocks were moved").toHaveCount(0);
});

test("a page made of sections leads to its own editor", async ({ page }) => {
  const s = shopWithPages();
  s.pages = s.pages?.map((p) => (p.id === ABOUT ? { ...p, kind: "page" } : p));
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  await browseTo(page, shown.locator("header").getByRole("link", { name: "O nás" }), "O nás");
  await shown.locator("main").getByRole("heading", { level: 2 }).click();
  await expect(beside(page).getByRole("link", { name: "Edit this page" })).toHaveAttribute(
    "href",
    `/content/pages/${ABOUT}`,
  );
  await expect(title(page), "its text has a draft, so it is not changed here").toHaveCount(0);
});

test("blocks the shop leaves out make the page open without choosing one", async ({ page }) => {
  const s = shopWithPages();
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  await browseTo(page, shown.locator("header").getByRole("link", { name: "O nás" }), "O nás");
  s.pages?.[0]?.translations[0]?.blocks.splice(0, 0, { type: "rich_text", html: "<p>Nové</p>" });
  await shown.locator("main").getByRole("heading", { level: 2 }).click();
  await expect(title(page)).toBeVisible();
  await settled(page);
  await expect(beside(page).locator("[data-block] :focus")).toHaveCount(0);
});

test("a blog post opens from its card, and a page nobody knows says so", async ({ page }) => {
  const s = shopWithPages();
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  await shown.locator("#home-blog").getByRole("link").click();
  await expect(title(page)).toHaveValue("Mikiny");
  await expect(title(page)).toBeFocused();
  await shown.locator("#home-blog img").click();
  await expect(beside(page).locator('[data-part="image"] :focus')).toHaveCount(1);
  await shown.locator("footer").getByRole("link", { name: "Podmínky" }).click();
  await expect(beside(page)).toContainText("This belongs to a page.");
  await expect(beside(page).getByRole("link", { name: "Open pages" })).toHaveAttribute(
    "href",
    "/content/pages",
  );
});

test("unsaved text is not replaced without a question", async ({ page }) => {
  const s = shopWithPages();
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  await shown.locator("#home-blog").getByRole("link").click();
  await title(page).fill("Rozepsané");
  const question = page.getByRole("dialog", { name: "Discard unsaved changes?" });
  const leave: (() => Promise<void>)[] = [
    () => shown.locator("header").getByRole("link", { name: "Demo" }).click(),
    () => shown.locator("#s-story h2").click(),
    () => button(page, "Back to the sections").click(),
    async () => {
      await shown.locator("#featured img").first().click();
      await page.getByTestId("pointed").getByRole("link").click();
    },
  ];
  for (const go of leave) {
    await go();
    await expect(question).toBeVisible();
    await question.getByRole("button", { name: "Keep editing" }).click();
    await expect(question).toHaveCount(0);
    await expect(title(page)).toHaveValue("Rozepsané");
    await expect(page).toHaveURL(/\/home-page$/);
  }
  await shown.locator("#s-story h2").click();
  await question.getByRole("button", { name: "Discard changes" }).click();
  await expect(field(page, "s-story", "heading")).toBeFocused();
  await expect(beside(page)).toHaveCount(0);
  await shown.locator("#home-blog").getByRole("link").click();
  await expect(title(page)).toHaveValue("Mikiny");
  expect(s.puts).toEqual([]);
});

test("the same address in another language is another text", async ({ page }) => {
  const s = shopWithPages();
  s.menus = { main: [link("Kontakt", "/pages/kontakt")], footer: [] };
  const contact = (id: string, locale: string, text: string): ShopPage => ({
    id,
    kind: "legal",
    translations: [{ locale, title: text, slug: "kontakt", blocks: [] }],
  });
  s.pages = [contact(ABOUT, "cs", "Kontakt"), contact(POST, "sk", "Kontakty")];
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  const top = shown.getByRole("heading", { level: 1 });
  const entry = shown.locator("header").getByRole("link", { name: "Kontakt" });
  await browseTo(page, entry, "Kontakt");
  await top.click();
  await title(page).fill("Napište nám");
  await expect(top).toHaveText("Napište nám");
  await page.getByLabel("Market", { exact: true }).selectOption({ label: "Slovakia" });
  await expect(top).toHaveText("Vítejte");
  await editable(page);
  await browseTo(page, entry, "Kontakty");
  await settled(page);
  await expect(top, "a Czech text is not shown on the Slovak page").toHaveText("Kontakty");
  await top.click();
  const question = page.getByRole("dialog", { name: "Discard unsaved changes?" });
  await question.getByRole("button", { name: "Discard changes" }).click();
  await expect(title(page)).toHaveValue("Kontakty");
  await expect(title(page)).toBeFocused();
});

test("the same address in another market is another page", async ({ page }) => {
  const s = shopWithPages();
  s.menus = { main: [link("Kontakt", "/pages/kontakt")], footer: [] };
  const help = (id: string, locale: string, text: string): ShopPage => ({
    id,
    kind: "legal",
    translations: [{ locale, title: text, slug: "kontakt", blocks: [] }],
  });
  const czech = help(ABOUT, "cs", "Česká pomoc");
  const slovak = help(POST, "sk", "Slovenská pomoc");
  s.pages = [czech, slovak];
  await open(page, [s]);
  await page.route("**/admin/v1/markets", (route) =>
    route.fulfill({
      headers: { "access-control-allow-origin": "*", "access-control-allow-headers": "*" },
      json: {
        items: [
          {
            id: CZ,
            name: "Czechia",
            is_default: true,
            default_locale: "cs",
            locales: ["cs", "en"],
          },
          { id: SK, name: "Slovakia", default_locale: "sk", locales: ["sk", "en"] },
        ],
      },
    }),
  );
  await page.reload();
  const shown = inFrame(page);
  const top = shown.getByRole("heading", { level: 1 });
  const inEnglish = async (heading: string) => {
    await page.getByRole("combobox", { name: "Language", exact: true }).selectOption("en");
    await expect(shown.locator("html")).toHaveAttribute("lang", "en");
    await editable(page);
    await browseTo(page, shown.locator("header").getByRole("link", { name: "Kontakt" }), heading);
    await top.click();
    await expect(title(page)).toBeFocused();
  };
  await inEnglish("Česká pomoc");
  await expect(title(page)).toHaveValue("Česká pomoc");
  s.pages = [slovak, czech];
  await page.getByLabel("Market", { exact: true }).selectOption({ label: "Slovakia" });
  await expect(shown.locator("html")).toHaveAttribute("lang", "sk");
  await inEnglish("Slovenská pomoc");
  await expect(title(page)).toHaveValue("Slovenská pomoc");
  await title(page).fill("Pomoc");
  await beside(page).locator("button[type=submit]").click();
  await expect.poll(() => s.puts).toEqual([`/pages/${POST}`]);
});

test("a menu entry is chosen by its words too, in the header, the footer and the drawer", async ({
  page,
}) => {
  const s = shopWithPages();
  s.menus = {
    main: [link("O nás", "/pages/o-nas"), link("Trika", "/c/trika"), link("Akce", "/c/akce")],
    footer: [link("Kdo jsme", "/pages/o-nas"), link("Akce", "/c/akce")],
  };
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  const drawer = shown.locator("#drawer");
  const dialog = page.getByRole("dialog", { name: "Edit entry" });
  const named = dialog.getByRole("textbox", { name: /Czech/ });
  const tab = (name: string) => beside(page).getByRole("tab", { name });
  await shown.getByRole("button", { name: "Menu" }).click();
  await drawer.getByRole("link", { name: "Kdo jsme" }).click();
  await expect(named).toHaveValue("Kdo jsme");
  await page.keyboard.press("Escape");
  await expect(tab("Footer")).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Escape");

  await shown.locator("footer").getByRole("link", { name: "Akce" }).click();
  await settled(page);
  await expect(dialog, "both menus have it").toHaveCount(0);

  s.menus.main?.reverse();
  await button(page, "Back to the sections").click();
  await shown.locator("header").getByRole("link", { name: "O nás" }).click();
  await expect(tab("Header")).toHaveAttribute("aria-selected", "true");
  await settled(page);
  await expect(dialog, "somebody moved the entries meanwhile").toHaveCount(0);
});

test("an entry for the home page belongs to its menu, not to the logo", async ({ page }) => {
  const s = shopWithPages();
  s.menus = { main: [link("Trika", "/c/trika")], footer: [link("Domů", "/")] };
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  await shown
    .locator("#drawer ul")
    .last()
    .evaluate((list) => {
      list.replaceWith(...Array.from(list.querySelectorAll("a")));
    });
  await shown.getByRole("button", { name: "Menu" }).click();
  await shown.locator("#drawer").getByRole("link", { name: "Domů" }).click();
  await expect(
    page.getByRole("dialog", { name: "Edit entry" }).getByRole("textbox", { name: /Czech/ }),
  ).toHaveValue("Domů");
  await page.keyboard.press("Escape");
  await shown.locator("header").getByRole("link", { name: "Demo" }).click();
  await expect(besideTitle(page, "Name and logo")).toBeVisible();
});

test("a page and a menu open in the language of the picture that was clicked", async ({ page }) => {
  const s = shopWithPages();
  const about = s.pages?.[0]?.translations;
  about?.push({ locale: "en", title: "About us", slug: "about", blocks: [] });
  s.menus = {
    main: [{ ...link("O nás", "/pages/o-nas"), label_i18n: { cs: "O nás", en: "About" } }],
    footer: [],
  };
  await open(page, [s]);
  await speakIn(page, "cs", "en");
  await editable(page);
  const shown = inFrame(page);
  const top = shown.getByRole("heading", { level: 1 });
  await page.getByText("Browse", { exact: true }).click();
  await shown.getByRole("link", { name: "English" }).click();
  await expect(shown.locator("html")).toHaveAttribute("lang", "en");
  await browseTo(page, shown.locator("header").getByRole("link", { name: "About" }), "About us");
  await top.click();
  await expect(title(page)).toBeFocused();
  await expect(title(page)).toHaveValue("About us");
  await title(page).fill("Our story");
  await expect(top).toHaveText("Our story");
  await title(page).fill("About us");
  await beside(page).getByRole("tab", { name: "Czech" }).click();
  await expect(title(page)).toHaveValue("O nás");
  await shown.locator("header").getByRole("link", { name: "About" }).click();
  await page
    .getByRole("dialog", { name: "Discard unsaved changes?" })
    .getByRole("button", { name: "Discard changes" })
    .click();
  const entry = page.getByRole("dialog", { name: "Edit entry" });
  await expect(entry.getByRole("textbox", { name: /English/ })).toHaveValue("About");
});

test("a page in a language the market does not offer opens no editor", async ({ page }) => {
  const s = shopWithPages();
  s.menus = { main: [link("Trika", "/c/trika")], footer: [] };
  await open(page, [s]);
  await editable(page);
  await page.getByText("Browse", { exact: true }).click();
  await inFrame(page).getByRole("link", { name: "English" }).click();
  await expect(inFrame(page).locator("html")).toHaveAttribute("lang", "en");
  await page.getByText("Edit", { exact: true }).click();
  await editable(page);
  await inFrame(page).locator("header").getByRole("link", { name: "Trika" }).click();
  await expect(page.getByTestId("pointed")).toContainText("There is no field for this here");
  await expect(beside(page)).toHaveCount(0);
});

test("a section opens in the market of the picture that was clicked", async ({ page }) => {
  await open(page, [shopWithPages()]);
  await page.route("**/admin/v1/markets", (route) =>
    route.fulfill({
      headers: { "access-control-allow-origin": "*", "access-control-allow-headers": "*" },
      json: {
        items: [
          { id: CZ, name: "Czechia", is_default: true, default_locale: "cs", locales: ["cs"] },
          { id: SK, name: "Slovakia", default_locale: "sk", locales: ["sk", "cs"] },
        ],
      },
    }),
  );
  await page.reload();
  await editable(page);
  const shown = inFrame(page);
  await shown.locator("#home-blog").getByRole("link").click();
  await title(page).fill("Rozepsané");
  let release = () => {};
  const held = new Promise<void>((done) => {
    release = done;
  });
  await page.route("**/admin/v1/home/preview", async (route) => {
    await held;
    await route.fallback();
  });
  const market = page.getByLabel("Market", { exact: true });
  await market.selectOption({ label: "Slovakia" });
  await shown.locator("#s-story h2").click();
  const question = page.getByRole("dialog", { name: "Discard unsaved changes?" });
  await expect(question).toBeVisible();
  release();
  await expect(shown.locator("html")).toHaveAttribute("lang", "sk");
  await question.getByRole("button", { name: "Discard changes" }).click();
  await expect(field(page, "s-story", "heading")).toBeFocused();
  await expect(market.locator("option:checked")).toHaveText("Czechia");
});

test("no test can be made while an editor is open beside the preview", async ({ page }) => {
  const s = shopWithPages();
  s.draft = { ...s.live, hero: { title: { cs: "Léto" } } };
  s.revision = withDraft(s.draft).revision;
  await open(page, [s]);
  await editable(page);
  await expect(button(page, TEST_IT)).toBeVisible();
  await inFrame(page).locator("#home-blog").getByRole("link").click();
  await expect(title(page)).toBeFocused();
  await expect(button(page, TEST_IT)).toHaveCount(0);
  await button(page, "Back to the sections").click();
  await expect(button(page, TEST_IT)).toBeVisible();
});

test("an entry is not chosen in a menu somebody switched to meanwhile", async ({ page }) => {
  const s = shopWithPages();
  s.menus = {
    main: [link("O nás", "/pages/o-nas"), link("Trika", "/c/trika")],
    footer: [link("O nás", "/c/o-nas"), link("Kontakt", "/c/kontakt")],
  };
  await open(page, [s]);
  await editable(page);
  const header = inFrame(page).locator("header");
  const tab = (name: string) => beside(page).getByRole("tab", { name });
  await inFrame(page).locator("header").getByRole("link", { name: "Demo" }).click();
  let release = () => {};
  const held = new Promise<void>((done) => {
    release = done;
  });
  let reads = 0;
  await page.route("**/admin/v1/menus", async (route) => {
    if (route.request().method() === "GET" && ++reads > 1) await held;
    await route.fallback();
  });
  await header.getByRole("link", { name: "O nás" }).click();
  await expect(tab("Header")).toHaveAttribute("aria-selected", "true");
  await expect.poll(() => reads).toBe(2);
  await tab("Footer").click();
  await expect(tab("Footer")).toHaveAttribute("aria-selected", "true");
  release();
  await settled(page);
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(tab("Footer")).toHaveAttribute("aria-selected", "true");
  await header.getByRole("link", { name: "O nás" }).click();
  await expect(
    page.getByRole("dialog").getByRole("textbox", { name: /Czech/ }),
    "the next click chooses again",
  ).toHaveValue("O nás");
  await page.keyboard.press("Escape");
  await expect(tab("Header")).toHaveAttribute("aria-selected", "true");
});

test("a block the theme leaves out does not make another one the clicked one", async ({ page }) => {
  const s = shopWithPages();
  const text = s.pages?.[0]?.translations[0];
  if (text)
    text.blocks = [
      { type: "product_grid", title: "", products: [], product_ids: [] },
      { type: "heading", level: 2, text: "O nás" },
      { type: "button", label: "Napište nám", href: "/pages/kontakt" },
    ];
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  await browseTo(page, shown.locator("header").getByRole("link", { name: "O nás" }), "O nás");
  await shown.locator("main").getByRole("heading", { level: 2 }).click();
  await expect(title(page)).toBeVisible();
  await settled(page);
  await expect(beside(page).locator("[data-block] :focus")).toHaveCount(0);
});

test("a draft with the same address is not taken for the page shoppers see", async ({ page }) => {
  const s = shopWithPages();
  const at = (id: string, locale: string, text: string): ShopPage => ({
    id,
    kind: "legal",
    translations: [{ locale, title: text, slug: "o-nas", blocks: [] }],
  });
  s.pages = [{ ...at(POST, "cs", "Rozepsaná"), status: "draft" }, at(ABOUT, "sk", "O nás")];
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  await browseTo(page, shown.locator("header").getByRole("link", { name: "O nás" }), "O nás");
  await shown.locator("main").getByRole("heading", { level: 1 }).click();
  await expect(title(page)).toHaveValue("O nás");
});

test("the picture follows a discarded title and a new address", async ({ page }) => {
  const s = shopWithPages();
  await open(page, [s]);
  await editable(page);
  const shown = inFrame(page);
  const top = shown.locator("main").getByRole("heading", { level: 1 });
  await browseTo(page, shown.locator("header").getByRole("link", { name: "O nás" }), "O nás");
  await top.click();
  await title(page).fill("Rozepsané");
  await expect(top).toHaveText("Rozepsané");
  await button(page, "Back to the sections").click();
  await page.getByRole("dialog").getByRole("button", { name: "Discard changes" }).click();
  await expect(top).toHaveText("O nás");

  await editable(page);
  await top.click();
  await title(page).fill("O dílně");
  await beside(page).locator("summary", { hasText: "Search engines" }).click();
  await beside(page).getByRole("textbox", { name: "Web address" }).fill("o-dilne");
  await beside(page).locator("button[type=submit]").click();
  await expect(async () => {
    const path = await shown.locator("body").evaluate(() => location.pathname);
    expect(path).toBe("/cs/pages/o-dilne");
  }).toPass({ timeout: 10_000 });
  await expect(top).toHaveText("O dílně");
  await editable(page);
  await title(page).fill("O naší dílně");
  await expect(top, "typing goes on showing").toHaveText("O naší dílně");
});

test("the picture goes only to a page or post of the shop", async ({ page }) => {
  await open(page, [shopWithPages()]);
  await editable(page);
  await page.route("**/evil.example/**", (route) => route.fulfill({ body: "elsewhere" }));
  const frame = page.locator('iframe[title="Preview"]');
  for (const to of ["//evil.example/", "/pages/../search", "/_p/checkout/start", "javascript:0"]) {
    await frame.evaluate((el: HTMLIFrameElement, path) => {
      el.contentWindow?.postMessage({ type: "edit-reload", from: "/", to: path }, "*");
    }, to);
    await settled(page);
    await expect(inFrame(page).getByRole("heading", { level: 1 }), to).toHaveText("Léto");
    await editable(page);
  }
});

test("leaving the page for another one of the admin asks first", async ({ page }) => {
  await open(page, [shopWithPages()]);
  const orders = page.getByRole("link", { name: "Orders", exact: true });
  await orders.click();
  await expect(page).toHaveURL(/\/orders/);
  await page.goBack();
  await editable(page);
  await inFrame(page).locator("#home-blog").getByRole("link").click();
  await title(page).fill("Rozepsané");
  const question = page.getByRole("dialog", { name: "Discard unsaved changes?" });
  for (const go of [() => orders.click(), () => page.goForward()]) {
    await go();
    await expect(question).toBeVisible();
    await question.getByRole("button", { name: "Keep editing" }).click();
    await expect(page).toHaveURL(/\/home-page$/);
    await expect(title(page)).toHaveValue("Rozepsané");
  }
  await orders.click();
  await question.getByRole("button", { name: "Discard changes" }).click();
  await expect(page).toHaveURL(/\/orders/);
});

test("staff without the right read who can change the logo", async ({ page }) => {
  const s = shopWithPages();
  s.role = "staff";
  await open(page, [s]);
  await editable(page);
  await inFrame(page).locator("header").getByRole("link", { name: "Demo" }).click();
  await expect(beside(page)).toContainText("Only owners and admins");
  await expect(beside(page).getByRole("textbox", { name: "Shop name" })).toBeDisabled();
  await expect(beside(page).getByRole("button", { name: "Save", exact: true })).toHaveCount(0);
  await expect(besideTitle(page, "Name and logo")).toBeFocused();
});

for (const [locale, back, preview] of [
  ["en", "Back to the sections", "Back to the preview"],
  ["cs", "Zpět na sekce", "Zpět na náhled"],
  ["sk", "Späť na sekcie", "Späť na náhľad"],
] as const)
  test(`the editors beside the preview work on a phone and by keyboard (${locale})`, async ({
    browser,
  }) => {
    const context = await browser.newContext({
      viewport: { width: 390, height: 844 },
      hasTouch: true,
      isMobile: true,
    });
    const page = await context.newPage();
    await open(page, [shopWithPages()], locale);
    const shown = page.locator("iframe").contentFrame();
    await expect(shown.locator("[data-edit-mark]")).toBeAttached();
    const frameTitle = (await page.locator("iframe").getAttribute("title")) ?? "";
    await shown.locator("#home-blog").getByRole("link").tap();
    const post = beside(page).locator('[data-part="title"] input');
    await expect(post).toBeFocused();
    await expect(post).toBeInViewport();
    expect(await tooWide(page)).toEqual([]);
    await expectAccessible(page, `page beside (${locale})`, { withoutFrame: frameTitle });
    await page.getByRole("button", { name: preview }).tap();
    await expect(page.locator("#home-preview")).toBeFocused();
    await shown.locator("header").getByRole("link", { name: "Demo" }).focus();
    await page.keyboard.press("Enter");
    await expect(beside(page).locator("input[type=text]").first()).toBeFocused();
    await expectAccessible(page, `logo beside (${locale})`, { withoutFrame: frameTitle });
    await page.getByRole("button", { name: back }).press("Enter");
    await expect(page.locator("#home-sections")).toBeFocused();
    await expect(list(page)).toBeVisible();
    await context.close();
  });

const askAi = (page: Page) =>
  page.getByTestId("pointed").getByRole("link", { name: "Ask AI to change this" });

test("a place without a field starts a request to AI that names it, and sends nothing", async ({
  page,
}) => {
  test.setTimeout(90_000);
  const s = shopWithPages();
  await open(page, [s]);
  const shown = inFrame(page);
  const header = shown.locator("header");
  const about = header.getByRole("link", { name: "O nás" });
  const places: [Locator, string, [Locator, string]?][] = [
    [header.getByRole("link", { name: "Účet" }), "In the header of the shop: "],
    [shown.getByRole("button", { name: "Cookies" }), "In the footer of the shop: "],
    [shown.getByText("Vrácení do 30 dnů"), "In the line with delivery and returns: "],
    [shown.getByRole("heading", { name: "Pro vás" }), "On the home page: "],
    [shown.getByText("Cookies?"), "In the shop: "],
    [
      shown.getByRole("heading", { level: 1 }),
      "On the search page: ",
      [header.getByRole("link", { name: "Hledat" }), "Page /search"],
    ],
    [shown.getByRole("link", { name: "Domů" }), "On text pages: ", [about, "O nás"]],
  ];
  for (const [clicked, sentence, first] of places) {
    await page.goto("/home-page");
    await editable(page);
    if (first) await browseTo(page, ...first);
    await clicked.click();
    await expect(askAi(page)).toBeFocused();
    await page.keyboard.press("Enter");
    const request = page.getByRole("textbox", { name: "Your wish" });
    await expect(request).toHaveValue(sentence);
    await expect(request).toBeFocused();
    await page.keyboard.type("bigger");
    await expect(request, "the cursor stands at the end").toHaveValue(`${sentence}bigger`);
  }
  expect(s.askedAi, "nothing is sent").toBeUndefined();
});

test("a section the theme does not show asks for the home page", async ({ page }) => {
  const s = shopWithTheme();
  s.supported = ["hero"];
  await open(page, [s]);
  await editable(page);
  await inFrame(page).locator("#s-story h2").click();
  await askAi(page).click();
  await expect(page.getByRole("textbox", { name: "Your wish" })).toHaveValue("On the home page: ");
});

test("who cannot ask AI reads why, and what to do instead", async ({ page }) => {
  const cases: [Partial<Shop>, string, string?, string?][] = [
    [{ role: "staff" }, "An owner or admin can ask AI to change it."],
    [{ ai: { provider: "disabled" } }, "AI is switched off", "Open the theme page", "/themes"],
    [
      { ai: { tokens_used: 100 } },
      "monthly AI allowance is used up",
      "See AI usage",
      "/settings/ai",
    ],
  ];
  const s = shopWithTheme();
  await open(page, [s]);
  for (const [change, why, action, to] of cases) {
    Object.assign(s, { role: undefined, ai: undefined }, change);
    await page.reload();
    await editable(page);
    await inFrame(page).getByRole("button", { name: "Cookies" }).click();
    const notice = page.getByTestId("pointed");
    await expect(notice).toContainText("There is no field for this here.");
    await expect(notice).toContainText(why);
    await expect(askAi(page)).toHaveCount(0);
    await expect(notice.locator(":focus")).toHaveCount(1);
    if (action)
      await expect(notice.getByRole("link", { name: action })).toHaveAttribute("href", to ?? "");
    else await expect(notice.getByRole("link")).toHaveCount(0);
  }
});

test("asking AI does not drop unsaved text without a question", async ({ page }) => {
  await open(page, [shopWithPages()]);
  await editable(page);
  await inFrame(page).locator("#home-blog").getByRole("link").click();
  await title(page).fill("Rozepsané");
  await inFrame(page).getByRole("button", { name: "Cookies" }).click();
  await askAi(page).click();
  const question = page.getByRole("dialog", { name: "Discard unsaved changes?" });
  await question.getByRole("button", { name: "Discard changes" }).click();
  await expect(page.getByRole("textbox", { name: "Your wish" })).toHaveValue(
    "In the footer of the shop: ",
  );
});

for (const [locale, ask, sentence] of [
  ["en", "Ask AI to change this", "In the footer of the shop: "],
  ["cs", "Požádat AI o změnu", "V patičce obchodu: "],
  ["sk", "Požiadať AI o zmenu", "V pätičke obchodu: "],
] as const)
  test(`asking AI works on a phone and by keyboard (${locale})`, async ({ browser }) => {
    const context = await browser.newContext({
      viewport: { width: 390, height: 844 },
      hasTouch: true,
      isMobile: true,
    });
    const page = await context.newPage();
    await open(page, [shopWithTheme()], locale);
    const shown = page.locator("iframe").contentFrame();
    await expect(shown.locator("[data-edit-mark]")).toBeAttached();
    await shown.getByRole("button", { name: "Cookies" }).tap();
    const link = page.getByTestId("pointed").getByRole("link", { name: ask });
    await expect(link).toBeFocused();
    await expect(link).toBeInViewport();
    expect(await tooWide(page)).toEqual([]);
    const frameTitle = (await page.locator("iframe").getAttribute("title")) ?? "";
    await expectAccessible(page, `asking AI (${locale})`, { withoutFrame: frameTitle });
    await page.keyboard.press("Enter");
    await expect(page.locator("textarea").first()).toHaveValue(sentence);
    await expect(page.locator("textarea").first()).toBeFocused();
    await context.close();
  });

const { good } = JSON.parse(
  await readFile(join(root, "fixtures/components/schemas.json"), "utf8"),
) as { good: { stored: { key: string } }[] };
const withComponents = (name: string): Shop => ({
  ...shop(name),
  supported: [...TYPES, "component"],
  components: good.map(({ stored }) => stored),
  picture: "ready",
  categories: [{ id: nextId(), name: "Tašky" }],
  products: [nextId()],
});

test("a component is filled in through a form made from its settings", async ({ page }) => {
  test.setTimeout(90_000);
  const s = withComponents("Demo");
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, [s]);
  await button(page, "Add section").click();
  await page.getByRole("menuitem", { name: "Logo strip", exact: true }).click();
  const form = page.locator("#home-list > li").last();
  await expect(form.getByRole("heading", { level: 3 })).toHaveText(/^Logo strip/);
  await expect(form.locator("button[aria-expanded]").first()).toBeFocused();

  const type = async (name: string, text: string) => {
    const box = form.getByRole("textbox", { name, exact: true }).first();
    await box.focus();
    await page.keyboard.type(text);
    await expect(box, name).toBeFocused();
  };
  await type("Heading", "Značky");
  await expect(form.getByRole("heading", { level: 3 })).toHaveText("Logo strip Značky");
  const story = form.getByRole("textbox", { name: "Story" });
  await expect(story).toHaveAccessibleDescription(
    /^Needed: the section does not show without it\./,
  );
  await type("Story", "První.");
  await expect(story).toHaveAccessibleDescription(
    /^Each line is a paragraph, at most 20\. 6 of at most 2000/,
  );
  await type("Body", "Tučně");
  await type("Link", "/c/tricka");
  await type("Button text", "Víc");
  await type("Button link", "/blog");
  await form.getByRole("group", { name: "Photo" }).first().getByRole("combobox").selectOption(CZ);
  await type("Picture description", "Dílna");
  await form.getByRole("radio", { name: "Plain" }).check();
  await form.getByRole("checkbox", { name: "Dark" }).press("Space");
  await form.getByRole("spinbutton", { name: "Columns" }).fill("9");
  await expect(form.getByRole("spinbutton", { name: "Columns" })).toHaveAccessibleDescription(
    "A whole number from -2 to 6.",
  );
  await form.getByRole("spinbutton", { name: "Columns" }).fill("4");
  await form.getByRole("checkbox", { name: "Product 1" }).press("Space");
  await form.getByLabel("Category", { exact: true }).selectOption({ label: "Tašky" });

  await form.getByRole("tab", { name: "Slovak" }).click();
  await expect(form.getByRole("textbox", { name: "Heading", exact: true })).toHaveValue("");
  await type("Heading", "Značky SK");

  await button(page, "Add another: Logos").click();
  await expect(button(page, "1. Not filled in yet")).toBeFocused();
  await expect(form.getByText("Needed: this item does not show without it.")).toHaveCount(1);
  await form.getByRole("textbox", { name: "Name" }).fill("Bobor");
  await button(page, "Add another: Logos").click();
  await form.getByRole("textbox", { name: "Name" }).fill("Vydra");
  await button(page, "Move up: 2. Vydra").press("Enter");
  await expect(button(page, "Move down: 1. Vydra")).toBeFocused();
  await expect(form.getByText("1. Vydra: moved. 2 in the list.")).toBeAttached();

  await expect(saved(page)).toHaveText(SAVED);
  expect(last(s)?.sections.at(-1)).toMatchObject({
    type: "component",
    component: "logo-strip",
    settings: {
      heading: { cs: "Značky", sk: "Značky SK" },
      story: { cs: "První." },
      body: { cs: expect.stringContaining("Tučně") },
      photo: { asset_id: CZ, alt: { cs: "Dílna" } },
      link: "/c/tricka",
      more: { label: { cs: "Víc" }, href: "/blog" },
      look: "plain",
      dark: false,
      columns: 4,
      goods: s.products,
      shelf: s.categories?.[0]?.id,
      logos: [{ heading: { sk: "Vydra" } }, { heading: { sk: "Bobor" } }],
    },
  });
  expect(await tooWide(page)).toEqual([]);
  await expectAccessible(page, "a component");

  await button(page, "Remove: 2. Bobor").click();
  await expect(button(page, "Add another: Logos")).toBeFocused();
  await expect
    .poll(() => last(s)?.sections.at(-1))
    .toMatchObject({ settings: { logos: [{ heading: { sk: "Vydra" } }] } });
});

test("a refusal inside a list opens the item it is about", async ({ page }) => {
  const s = withComponents("Demo");
  s.live.sections.push({
    id: "s-logos",
    type: "component",
    component: "logo-strip",
    settings: { logos: [{ heading: { cs: "Bobr" } }, { heading: { cs: "Vydra" } }] },
  });
  s.refuse = () => ({
    status: 422,
    code: "home_picture_undescribed",
    field: "s-logos.logos.1.image",
  });
  await open(page, [s]);
  const form = page.locator('[data-section="s-logos"]');
  await form.locator("button[aria-expanded]").first().click();
  await form.getByRole("textbox", { name: "Note" }).fill("x");
  await expect(saved(page)).toHaveText(/^Not saved\. Logo strip: x:/);
  await button(page, "Go to the field").click();
  await expect(button(page, "2. Vydra")).toHaveAttribute("aria-expanded", "true");
  await expect(form.getByRole("group", { name: "Logo" }).getByRole("combobox")).toBeFocused();
});

test("a picture that is a link asks for a description, not for decoration", async ({ page }) => {
  const s = withComponents("Demo");
  s.live.sections = [
    {
      id: "s-l",
      type: "component",
      component: "logo-strip",
      settings: { photo: { asset_id: CZ } },
    },
  ];
  await open(page, [s]);
  const form = page.locator('[data-section="s-l"]');
  await form.locator("button[aria-expanded]").first().click();
  const decoration = form.getByRole("checkbox", { name: "Only decoration" });
  await decoration.press("Space");
  await expect(form.getByRole("textbox", { name: "Picture description" })).toHaveCount(0);
  await form.getByRole("textbox", { name: "Link", exact: true }).fill("/blog");
  await expect(decoration).toHaveCount(0);
  const description = form.getByRole("textbox", { name: "Picture description" });
  await expect(description).toHaveAccessibleDescription(/^Needed, because the picture is a link/);
  await description.fill("Bobr");
  await expect(saved(page)).toHaveText(SAVED);
  expect(last(s)?.sections[0]).toMatchObject({
    settings: { photo: { asset_id: CZ, alt: { cs: "Bobr" } }, link: "/blog" },
  });
  await form.getByRole("textbox", { name: "Heading", exact: true }).fill("Značky");
  await expect(decoration).toHaveCount(1);
});

test("a component that the theme lacks keeps its values and says so", async ({ page }) => {
  const s = withComponents("Demo");
  const gone = { type: "component", component: "opening-hours", settings: { a: 1 } };
  s.live.sections = [{ id: "s-gone", ...gone }];
  await open(page, [s]);
  const row = page.locator('[data-section="s-gone"]');
  await expect(row.getByRole("heading", { level: 3 })).toHaveText("Opening hours");
  await expect(row).toContainText(NOT_SHOWN);
  await button(page, "Add section").click();
  await page.getByRole("menuitem", { name: "Nothing to set" }).click();
  await expect(saved(page)).toHaveText(SAVED);
  expect(last(s)?.sections[0]).toEqual({ id: "s-gone", ...gone });
});
