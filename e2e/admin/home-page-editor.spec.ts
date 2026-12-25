import { expect, type Locator, type Page, type Route, test } from "@playwright/test";
import { expectAccessible, tooWide } from "./support.ts";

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
interface Shop {
  name: string;
  live: Content;
  draft?: Content;
  revision: Revision;
  liveChanged?: boolean;
  changedBy?: string;
  supported: string[];
  test?: { id: string; name: string };
  picture?: "processing" | "ready";
  categories?: { id: string; name: string }[];
  products?: string[];
  missing?: (page: Content) => { section: string; locale: string }[];
  versions?: object[];
  lost?: Section[] | "unknown";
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
let count = 0;
const nextId = () => `0193d1f0-0000-7000-8000-${String(++count).padStart(12, "0")}`;

async function open(page: Page, shops: Shop[]) {
  const cors = {
    "access-control-allow-origin": "*",
    "access-control-allow-headers": "*",
    "access-control-allow-methods": "*",
  };
  const part = (v: object) => Buffer.from(JSON.stringify(v)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const claims = { sub: "owner", email: "owner@lnen.example", exp: now + 3600, iat: now };
  await page.addInitScript(() => localStorage.setItem("admin.locale", "en"));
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
    const { pathname, port, protocol } = new URL(request.url());
    const call = `${request.method()} ${pathname.replace("/admin/v1", "")}`;
    const s = shops[SHOPS.indexOf(request.headers()["x-tenant-id"] ?? "")] ?? shops[0];
    if (request.method() === "OPTIONS" || !s) return route.fulfill({ headers: cors });
    const json = (body: unknown) => route.fulfill({ headers: cors, json: body });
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
            role: "owner",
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
            ? { id: s.revision.draft, live_changed: s.liveChanged ?? false, ...s.draft }
            : null,
          revision: s.revision,
          changed_by: s.changedBy ?? null,
          supported_sections: s.supported,
          missing_translations: s.missing?.(s.draft ?? s.live) ?? [],
          empty_sections: [{ section: "home-blog", market: SK, reason: "no_posts" }],
          standard: {
            title: { cs: "Vítejte", sk: "Vitajte", en: "Welcome" },
            subtitle: {},
            cta: {},
          },
          hero_test: s.test ?? null,
          winner_since: null,
        });
      case "PUT /home/draft": {
        const { hero, sections, revision } = request.postDataJSON();
        s.saves.push({ hero, sections, revision });
        await s.hold;
        const no = s.refuse?.({ hero, sections });
        if (no) return refuse(route, no.status, no.code, no.field);
        if (JSON.stringify(revision) !== JSON.stringify(s.revision))
          return refuse(route, 409, "home_draft_changed");
        if (s.test && JSON.stringify(hero) !== JSON.stringify(s.live.hero))
          return refuse(route, 409, "hero_test_running");
        s.draft = { hero, sections };
        s.revision = { ...s.revision, draft: nextId() };
        s.liveChanged = false;
        return json({ id: s.revision.draft });
      }
      case "DELETE /home/draft":
        s.draft = undefined;
        s.revision = { ...s.revision, draft: null };
        return route.fulfill({ headers: cors, status: 204 });
      case "POST /home/publish":
        if (request.postDataJSON().draft !== s.revision.draft || !s.draft)
          return refuse(route, 409, "home_draft_changed");
        s.live = s.draft;
        s.revision = { live: s.revision.draft, draft: null };
        s.draft = undefined;
        return route.fulfill({ headers: cors, status: 204 });
      case "POST /home/preview": {
        const { locale, market } = request.postDataJSON();
        return json({
          url: `${protocol}//preview-1--${market === SK ? "sk" : "cz"}.localhost:${port}/${locale}?preview_token=t`,
          expires_at: new Date(Date.now() + 3_600_000).toISOString(),
        });
      }
      case "GET /home/versions":
        return json({ items: s.versions ?? [] });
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
    return route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><html lang="en"><title>Shop</title><h1>${host.split(".")[0]}${pathname}</h1></html>`,
    });
  });
  await page.goto("/home-page");
  await expect(page.getByRole("heading", { name: "Sections" })).toBeVisible();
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
  s.liveChanged = true;
  await open(page, [s]);
  const title = "The live page was changed after this draft was saved";
  await expect(page.getByText(title, { exact: true })).toBeVisible();
  await button(page, "Move down: Categories: Large cards").click();
  await expect(saved(page)).toHaveText(SAVED);
  await expect(page.getByText(title, { exact: true }), "a save does not hide it").toBeVisible();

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
  await button(page, "Publish version 2 for everyone").click();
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
  await button(page, "Publish version 2 for everyone").click();
  await expect(dialog).toContainText(unknown, { timeout: 15_000 });
  await expect(
    dialog.getByRole("button", { name: "Publish version 2 for everyone" }),
  ).toBeEnabled();
});
