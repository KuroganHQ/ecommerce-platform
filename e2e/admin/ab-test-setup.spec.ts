import { expect, type Page, test } from "@playwright/test";
import { tabTo } from "../keyboard.ts";
import { admin, at, id, type Json, live, market, type Shop, version } from "./mock-shop.ts";
import { expectAccessible, tooWide } from "./support.ts";

const MADE = id("c", 1);
const main = (page: Page) => page.getByRole("main");
const button = (page: Page, name: string) => main(page).getByRole("button", { name, exact: true });
const compared = (page: Page) => page.getByLabel("What version A is compared with");
const heading = (page: Page, side: string) =>
  main(page)
    .getByRole("region", { name: side })
    .locator("iframe")
    .contentFrame()
    .getByRole("heading");
const needs = (page: Page) =>
  main(page).getByRole("alert").filter({ hasText: "The test cannot start yet" });

const experiment = (change: Json, more: Json = {}): Json => ({
  id: MADE,
  name: "home",
  version: 1,
  status: "draft",
  stop_reason: null,
  promoted_at: null,
  change,
  created_at: at(-1),
  started_at: null,
  stopped_at: null,
  ...more,
});
const draft = {
  id: id("c", 7),
  live_changed: false,
  hero: { title: { cs: "Léto" } },
  sections: [],
};

async function shopWith(page: Page, change: Json, more: Partial<Shop> = {}, locale = "en") {
  const shop = await admin(page, more, locale);
  shop.answer = async (path) => {
    if (path === "POST /admin/v1/experiments") {
      shop.experiments = [experiment(change), ...shop.experiments];
      return { status: 201, json: experiment(change) };
    }
    if (!path.endsWith("/start")) return undefined;
    shop.experiments = [experiment(change, { status: "running", started_at: at(0) })];
    return { status: 200, json: {} };
  };
  return shop;
}
const sent = (shop: Shop) => shop.sent.map(({ path, body }) => [path, body]);
const START = [`/admin/v1/experiments/${MADE}/start`, null];

test("a draft of the home page goes into a running test from one sentence", async ({ page }) => {
  const shop = await shopWith(page, { kind: "home", hero: draft.hero, sections: [] });
  shop.home = { ...shop.home, draft };
  await page.goto("/experiments");
  await main(page).getByRole("link", { name: "New test" }).first().click();
  await expect(compared(page)).toHaveValue("home");
  await expect(main(page).getByRole("region", { name: "New test" })).toHaveText(
    /Compare today's home page with .*, show it to every second visitor\. The version wins after which more people buy\./,
  );
  await expect(heading(page, "A, current version")).toHaveText("Version 1");
  await expect(heading(page, "B, new version")).toHaveText("Version 100");
  await expect(main(page).getByText("The first result is possible in about 8 weeks")).toBeVisible();
  await expect(needs(page)).toHaveCount(0);
  await expectAccessible(page, "a new test of the home page");
  await button(page, "Start the test").click();
  await expect(page).toHaveURL(new RegExp(`/experiments/${MADE}$`));
  await expect(main(page).getByText("Running", { exact: true })).toBeVisible();
  expect(sent(shop)).toEqual([
    ["/admin/v1/experiments", { name: "home", change: { kind: "home", draft: draft.id } }],
    START,
  ]);
});

test("a new text shows in version B while it is typed", async ({ page }) => {
  const hero = { title: { cs: "Trička, která drží tvar" } };
  const shop = await shopWith(page, { kind: "hero", hero });
  await page.goto("/experiments/new");
  await expect(compared(page)).toHaveValue("hero");
  await expect(needs(page)).toContainText("Version B has no text yet.");
  await expect(button(page, "Start the test")).toBeDisabled();
  await expect(button(page, "Prepare for later")).toBeDisabled();
  await needs(page).getByRole("button", { name: "Write the text" }).click();
  const headline = page.getByLabel("Headline", { exact: true });
  await expect(headline).toBeFocused();
  await expect(main(page).getByText("Now: Nová kolekce")).toBeVisible();
  await headline.fill(hero.title.cs);
  await expect(heading(page, "B, new version")).toHaveText(hero.title.cs);
  await expect(heading(page, "A, current version")).toHaveText("Version 1");
  await expect(needs(page)).toHaveCount(0);
  await button(page, "Prepare for later").click();
  await expect(page).toHaveURL(new RegExp(`/experiments/${MADE}$`));
  await expect(page.getByText("Test prepared")).toBeVisible();
  await expect(main(page).getByText("a different text in the main banner")).toBeVisible();
  await expect(button(page, "Start the test")).toBeEnabled();
  expect(sent(shop)).toEqual([
    ["/admin/v1/experiments", { name: "home-text", change: { kind: "hero", hero } }],
  ]);
});

test("the pictures follow the language of the open tab", async ({ page }) => {
  const sk = { ...market, id: id("c", 6), code: "sk", is_default: false, default_locale: "sk" };
  await admin(page, {
    markets: [
      { ...market, locales: ["cs", "en"] },
      { ...sk, locales: ["sk"] },
    ],
  });
  await page.goto("/experiments/new?with=hero");
  const type = async (language: string, text: string) => {
    await page.getByRole("tab", { name: language }).click();
    await page.getByLabel("Headline", { exact: true }).fill(text);
    await expect(heading(page, "B, new version")).toHaveText(text);
    await expect(heading(page, "A, current version")).toHaveText("Version 1");
  };
  await type("Czech", "Léto");
  await type("Slovak", "Leto");
  await type("English", "Summer");
  await page.getByRole("tab", { name: "Czech" }).click();
  await expect(heading(page, "B, new version")).toHaveText("Léto");

  await page.route("**/home/preview", (route) =>
    route.fulfill({
      headers: { "access-control-allow-origin": "*", "access-control-allow-headers": "*" },
      status: route.request().method() === "OPTIONS" ? 204 : 409,
      contentType: "application/problem+json",
      body: JSON.stringify({ status: 409, code: "no_domain" }),
    }),
  );
  await page.reload();
  await page.getByRole("tab", { name: "Slovak" }).click();
  await expect(
    main(page).getByText(
      "No market with this language has a verified domain, so there is no preview here.",
    ),
  ).toHaveCount(2);
  await expectAccessible(page, "a text without a preview");
});

test("what a draft changes is said beside the pictures", async ({ page }) => {
  const below = { id: id("c", 3), type: "blog", heading: { cs: "Z blogu" } };
  const shop = await admin(page);
  shop.home = { ...shop.home, draft: { ...draft, sections: [below] } };
  await page.goto("/experiments/new");
  const changes = main(page).getByRole("table", { name: "Home page" });
  await expect(changes.getByRole("row")).toHaveText([
    /Section\s*Compared with the live page/,
    /Léto\s*changed/,
    /Z blogu\s*added/,
  ]);
  await expectAccessible(page, "a new test with its changes");
});

test("another test can be prepared while AI is switched off", async ({ page }) => {
  const hero = { title: { cs: "Zima" } };
  const past = experiment(
    { kind: "hero", hero: { title: { cs: "Léto" } } },
    { id: id("c", 2), status: "stopped", stop_reason: "manual", stopped_at: at(-20) },
  );
  const shop = await shopWith(
    page,
    { kind: "hero", hero },
    { provider: "disabled", experiments: [past] },
  );
  await page.goto(`/experiments/${id("c", 2)}`);
  await main(page).getByRole("link", { name: "Prepare another test" }).click();
  await expect(page).toHaveURL(/\/experiments\/new$/);
  await page.getByLabel("Headline", { exact: true }).fill(hero.title.cs);
  await button(page, "Prepare for later").click();
  await expect(page).toHaveURL(new RegExp(`/experiments/${MADE}$`));
  expect(sent(shop)).toEqual([
    ["/admin/v1/experiments", { name: "home-text", change: { kind: "hero", hero } }],
  ]);
});

test("a version of the theme is chosen inside the sentence", async ({ page }) => {
  const change = { kind: "theme", revision_id: id("a", 2), revision_number: 2 };
  const upload = { change: "upload" };
  const shop = await shopWith(page, change, {
    versions: [version(3, upload), version(2, upload), live],
  });
  await page.goto("/experiments/new");
  await compared(page).selectOption("theme");
  const picked = page.getByLabel("Version of the theme");
  await expect(picked.getByRole("option")).toHaveCount(2);
  await picked.selectOption(id("a", 2));
  await expect(heading(page, "B, new version")).toHaveText("Version 2");
  await page.reload();
  await expect(picked).toHaveValue(id("a", 2));
  await button(page, "Start the test").click();
  await expect(page).toHaveURL(new RegExp(`/experiments/${MADE}$`));
  expect(sent(shop)).toEqual([
    [
      "/admin/v1/experiments",
      { name: "theme-v2", change: { kind: "theme", revision_id: id("a", 2) } },
    ],
    START,
  ]);
});

test("everything that stops a start is said before it, with the way to solve it", async ({
  page,
}) => {
  const running = experiment({ kind: "component" }, { id: id("c", 5), status: "running" });
  const shop = await admin(page, {
    experiments: [running],
    estimate: { buyers: 40, days: 56, weeks: 41, fits: false, cookie_page_ready: false },
  });
  shop.home = { ...shop.home, draft };
  await page.goto("/experiments/new");
  await expect(needs(page).getByRole("listitem")).toHaveCount(2);
  await expect(needs(page).getByRole("link", { name: "Open the running test" })).toHaveAttribute(
    "href",
    `/experiments/${id("c", 5)}`,
  );
  await expect(needs(page).getByRole("link", { name: "Open legal pages" })).toHaveAttribute(
    "href",
    "/content/legal",
  );
  await expect(button(page, "Start the test")).toBeDisabled();
  await expect(button(page, "Prepare for later")).toBeEnabled();
  await expect(main(page).getByText("Too few people buy for a test now")).toBeVisible();
  await expect(main(page).getByText(/use it without a test/)).toBeVisible();
  await expectAccessible(page, "a test that cannot start yet");

  shop.home = { ...shop.home, draft: { ...draft, hero: shop.home.hero } };
  await page.reload();
  await expect(needs(page)).toContainText("The draft looks the same as today's home page.");
  await expect(button(page, "Prepare for later")).toBeDisabled();
  await page.goto("/experiments/new?with=theme");
  await expect(needs(page)).toContainText("There is no other version of the theme");
  await page.goto("/experiments/new?with=home");
  shop.home = { ...shop.home, draft: null };
  await page.reload();
  await expect(needs(page).getByRole("link", { name: "Edit the home page" })).toHaveAttribute(
    "href",
    "/home-page",
  );
});

test("a start that failed is tried again with the same test", async ({ page }) => {
  const shop = await shopWith(page, { kind: "home", hero: draft.hero, sections: [] });
  shop.home = { ...shop.home, draft };
  const answer = shop.answer;
  shop.answer = async (path) =>
    path.endsWith("/start")
      ? { status: 500, json: { code: "internal", status: 500 } }
      : answer(path);
  const keys: (string | undefined)[] = [];
  page.on("request", (r) => {
    if (r.method() === "POST" && r.url().endsWith("/experiments"))
      keys.push(r.headers()["idempotency-key"]);
  });
  await page.goto("/experiments/new");
  await button(page, "Start the test").click();
  await expect(main(page).getByRole("alert")).toBeVisible();
  await expect(page).toHaveURL(/\/experiments\/new$/);
  shop.answer = answer;
  await button(page, "Start the test").click();
  await expect(page).toHaveURL(new RegExp(`/experiments/${MADE}$`));
  expect(keys).toHaveLength(2);
  expect(keys[0]).toBe(keys[1]);
});

test("an idea from insights opens the setup with the request filled in", async ({ page }) => {
  const shop = await admin(page);
  const insight = {
    id: id("c", 4),
    status: "open",
    score: 100,
    first_detected_on: "2026-12-01",
    last_detected_on: "2026-12-20",
    detection: { kind: "zero_result_search", query: "kabelka", searches: 12, days: 14 },
    hypothesis: {
      text: "People look for bags.",
      theme_prompt: "Show bags in the menu.",
      model: "fake",
      generated_at: at(-60),
    },
  };
  shop.answer = async (path) => {
    if (path === "GET /admin/v1/insights") return { status: 200, json: { items: [insight] } };
    if (path === "POST /admin/v1/themes/ai-runs")
      return { status: 422, json: { status: 422, code: "x" } };
    return undefined;
  };
  await page.goto("/insights");
  await button(page, "Test it").click();
  await expect(page).toHaveURL(/\/experiments\/new\?with=ai$/);
  await expect(page.getByRole("textbox", { name: "What should be different?" })).toHaveValue(
    "Show bags in the menu.",
  );
  await button(page, "Prepare the new version").click();
  await expect
    .poll(() => shop.sent.at(-1)?.body)
    .toEqual({
      prompt: "Show bags in the menu.",
      test_goal: "other",
      insight_id: insight.id,
    });
});

for (const [locale, choice, start, sentence] of [
  ["en", "What version A is compared with", "Start the test", /^Compare today's home page with/],
  ["cs", "S čím se verze A porovná", "Spustit test", /^Porovnat dnešní úvodní stránku s/],
  ["sk", "S čím sa verzia A porovná", "Spustiť test", /^Porovnať dnešnú úvodnú stránku s/],
] as const)
  test(`a test is set up by keyboard on a phone: ${locale}`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const shop = await shopWith(page, { kind: "home", hero: draft.hero, sections: [] }, {}, locale);
    shop.home = { ...shop.home, draft };
    await page.goto("/experiments/new");
    await expect(page.getByLabel(choice)).toHaveValue("home");
    await expect(main(page).getByRole("region").first()).toHaveText(sentence);
    expect(await tooWide(page)).toEqual([]);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth),
    ).toBeLessThanOrEqual(0);
    await expectAccessible(page, `a new test, ${locale}`);
    await tabTo(page, button(page, start));
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(new RegExp(`/experiments/${MADE}$`));
  });
