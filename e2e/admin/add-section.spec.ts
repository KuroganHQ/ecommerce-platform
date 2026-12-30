import { readdirSync, readFileSync } from "node:fs";
import { expect, type Page, test } from "@playwright/test";
import { admin, emptyHome, id, live, run, type Shop, version } from "./mock-shop.ts";
import { expectAccessible, root } from "./support.ts";

const folder = `${root}/themes/conversion/src/sections/custom`;
const ready = readdirSync(folder)
  .filter((file) => file.endsWith(".json"))
  .map((file) => ({
    key: file.slice(0, -5),
    ...JSON.parse(readFileSync(`${folder}/${file}`, "utf8")),
  }));
const team = {
  key: "team",
  name: { en: "Our team", cs: "Náš tým" },
  description: { en: "The people behind the shop" },
  category: "trust",
  settings: [],
};
const keys = ready.map((c) => c.key);
const home = (components: object[], sections: object[] = []) => ({
  ...emptyHome,
  sections,
  supported_sections: [
    "hero",
    "categories",
    "products",
    "for_you",
    "blog",
    "text_picture",
    "component",
  ],
  components,
});
const PAGE = id("c", 5);
const texts = { id: "page-text", type: "page_text", blocks: {} };
const banner = { id: "hero", type: "hero" };
const contentPage =
  (sections: object[], answer: object = {}) =>
  async (path: string) => {
    if (path === `GET /admin/v1/pages/${PAGE}`)
      return {
        status: 200,
        json: { id: PAGE, kind: "page", status: "draft", published_at: null, translations: [] },
      };
    if (path === `GET /admin/v1/pages/${PAGE}/sections`)
      return {
        status: 200,
        json: {
          ...home([...ready, { ...team, key: "hero" }], sections),
          hero: undefined,
          supported_sections: [...home([]).supported_sections, "page_text"],
        },
      };
    if (path === `GET /admin/v1/pages/${PAGE}/sections/versions`)
      return { status: 200, json: { items: [] } };
    if (path === `PUT /admin/v1/pages/${PAGE}/sections/draft`)
      return { status: 200, json: { id: id("c", 1) } };
    return library(answer)(path);
  };
const library = (answer: object) => async (path: string) => {
  if (path === "GET /admin/v1/themes/components")
    return { status: 200, json: { ready_made: keys, missing: [], version: null, ...answer } };
  if (path === "PUT /admin/v1/home/draft") return { status: 200, json: { id: id("c", 1) } };
  return undefined;
};
const dialog = (page: Page) => page.getByRole("dialog");
const choice = (page: Page, name: string) =>
  dialog(page).getByRole("button", { name, exact: true });

async function open(page: Page, shop: Partial<Shop>, language = "en", at = "/home-page") {
  const s = await admin(page, shop, language);
  await page.goto(at);
  await page
    .getByRole("button", { name: language === "en" ? "Add section" : "Přidat sekci" })
    .click();
  await expect(dialog(page)).toBeVisible();
  return s;
}

test("sections are found by kind, by word and by picture", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, { home: home([...ready, team]), answer: library({}) });
  await expect(dialog(page).locator("li img")).toHaveCount(ready.length + 5);
  for (const picture of await dialog(page).locator("li img").all()) {
    await picture.scrollIntoViewIfNeeded();
    await expect
      .poll(() => picture.evaluate((img: HTMLImageElement) => img.complete && img.naturalWidth))
      .toBe(480);
  }
  expect(await dialog(page).evaluate((el) => el.scrollWidth - el.clientWidth)).toBe(0);
  await expectAccessible(page, "add a section on a phone");

  await dialog(page).getByRole("tab", { name: "Trust" }).click();
  await expect(dialog(page).locator("li")).toHaveCount(4);
  await dialog(page).getByRole("tab", { name: "Yours" }).click();
  await expect(dialog(page).locator("li")).toHaveCount(1);
  await expect(choice(page, "Our team")).toHaveAccessibleDescription(/^Yours The people/);
  await dialog(page).getByRole("tab", { name: "All" }).click();
  const search = dialog(page).getByRole("searchbox", { name: "Find a section" });
  await search.fill("answers QUESTIONS");
  await expect(dialog(page).locator("li")).toHaveCount(1);
  await search.fill("unicorn");
  await expect(dialog(page).getByText("No section like that")).toBeVisible();
  await dialog(page).getByRole("button", { name: "Clear the search" }).click();

  await choice(page, "Questions and answers").click();
  await expect(dialog(page)).toHaveCount(0);
  const row = page.locator("#home-list > li").last();
  await expect(row.getByRole("heading", { level: 3 })).toHaveText(/^Questions and answers/);
  await expect(row.locator("button[aria-expanded]").first()).toBeFocused();
});

test("a section that is there often enough cannot be added again", async ({ page }) => {
  const blog = { id: "home-blog", type: "blog" };
  await open(page, { home: home(ready, [blog]), answer: library({}) });
  await expect(choice(page, "Blog")).toBeDisabled();
  await expect(choice(page, "Blog")).toHaveAccessibleDescription("At most 1 on the page.");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: "Add section" })).toBeFocused();

  const eleven = Array.from({ length: 11 }, (_, i) => ({
    id: `s-${i}`,
    type: "component",
    component: "steps",
    settings: {},
  }));
  await open(page, { home: home(ready, eleven), answer: library({}) });
  await expect(dialog(page).getByText("The page has 12 sections")).toBeVisible();
  await expect(choice(page, "Banner")).toBeDisabled();
});

test("a page has one text and one main banner, and the dialog says so", async ({ page }) => {
  await open(page, { answer: contentPage([texts]) }, "en", `/content/pages/${PAGE}`);
  const text = choice(page, "Text of the page");
  await expect(text).toBeDisabled();
  await expect(text).toHaveAccessibleDescription("At most 1 on the page.");
  await expect(dialog(page).locator("li img")).toHaveCount(ready.length + 7);
  await expect(choice(page, "Our team")).toHaveAccessibleDescription(/^Yours The people/);
  await expectAccessible(page, "add a section to a page");
  await choice(page, "Main banner").click();
  await expect(dialog(page)).toHaveCount(0);
  const first = page.locator("#home-list > li").first();
  await expect(first.getByRole("heading", { level: 3 })).toHaveText(/^Main banner/);
  await expect(first.locator("button[aria-expanded]").first()).toBeFocused();
  await page.getByRole("button", { name: "Add section" }).click();
  await expect(choice(page, "Main banner")).toBeDisabled();
  await expect(choice(page, "Main banner")).toHaveAccessibleDescription("At most 1 on the page.");
  await choice(page, "Banner").click();
  await expect(page.locator("#home-list > li")).toHaveCount(3);
});

test("a page takes twelve sections, its main banner counts and is not needed", async ({ page }) => {
  const steps = Array.from({ length: 10 }, (_, i) => ({
    id: `s-${i}`,
    type: "component",
    component: "steps",
    settings: {},
  }));
  const at = `/content/pages/${PAGE}`;
  await open(page, { answer: contentPage([texts, ...steps]) }, "en", at);
  await expect(dialog(page).getByText("The page has 12 sections")).toHaveCount(0);
  await choice(page, "Main banner").click();
  await page.getByRole("button", { name: "Add section" }).click();
  await expect(dialog(page).getByText("The page has 12 sections")).toBeVisible();
  await expect(choice(page, "Blog")).toBeDisabled();
  await expect(choice(page, "Banner")).toBeDisabled();
});

test("a page asks for the new sections and for one of its own like the home page", async ({
  page,
}) => {
  const made = { ...version(7, { status: "draft" }), change: "components" };
  const answer = contentPage([banner, texts], { missing: ready.slice(2, 5) });
  const s = await open(
    page,
    {
      answer: async (path) =>
        path === "POST /admin/v1/themes/revisions/components"
          ? { status: 201, json: made }
          : answer(path),
    },
    "en",
    `/content/pages/${PAGE}`,
  );
  await dialog(page).getByRole("button", { name: "Get the new sections" }).click();
  await expect(dialog(page).getByText("Version 7 has them.")).toBeVisible();
  expect(s.sent.map((x) => x.path)).toContain("/admin/v1/themes/revisions/components");
  await dialog(page).getByRole("button", { name: "Make your own" }).click();
  await dialog(page)
    .getByRole("textbox", { name: "What should the section show?" })
    .fill("Our team");
  await dialog(page).getByRole("button", { name: "Continue with AI" }).click();
  await expect(page).toHaveURL(/\/themes\/edit$/);
  await expect(page.locator("textarea")).toHaveValue("Make a new section for my pages: Our team");
});

test("a shop with its own theme gets the new sections as a version", async ({ page }) => {
  const made = { ...version(7, { status: "draft" }), change: "components" };
  let now: object | null = null;
  const s = await open(page, {
    home: home(ready.slice(0, 2)),
    answer: async (path) => {
      if (path === "POST /admin/v1/themes/revisions/components") {
        now = made;
        return { status: 201, json: made };
      }
      return library({ missing: ready.slice(2, 5), version: now })(path);
    },
  });
  const news = dialog(page).getByRole("status").filter({ hasText: "3 new sections" });
  await expect(news).toContainText("Your own changes stay");
  await expect(news).toContainText(ready[2].name.en);
  await news.getByRole("button", { name: "Get the new sections" }).click();
  await expect(news).toContainText("Version 7 has them.");
  expect(s.sent.map((x) => x.path)).toEqual(["/admin/v1/themes/revisions/components"]);
  const themes = news.getByRole("link", { name: "Go to Theme" });
  await expect(themes).toHaveAttribute("href", "/themes");
  await expect(themes).toBeFocused();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Add section" }).click();
  await expect(news).toContainText("Version 7 has them.");
  await expectAccessible(page, "new sections for an own theme");
});

test("a helper is told whom to ask", async ({ page }) => {
  await open(page, {
    role: "staff",
    home: home(ready.slice(0, 2)),
    answer: library({ missing: ready.slice(2, 3) }),
  });
  await expect(dialog(page).getByText("1 new section for your theme")).toBeVisible();
  await expect(dialog(page).getByText("Ask an admin of the shop to add them.")).toBeVisible();
  await expect(dialog(page).getByRole("button", { name: "Get the new sections" })).toHaveCount(0);
  await expect(dialog(page).getByRole("button", { name: "Make your own" })).toHaveCount(0);
});

test("a section of one's own starts as a wish for the AI", async ({ page }) => {
  await open(page, { home: home(ready), answer: library({}) }, "cs");
  await dialog(page).getByRole("button", { name: "Vytvořit vlastní" }).click();
  const wish = dialog(page).getByRole("textbox", { name: "Co má sekce ukazovat?" });
  await expect(wish).toBeVisible();
  await expectAccessible(page, "make your own section");
  await expect(dialog(page).getByRole("link", { name: /v kódu vzhledu$/ })).toHaveAttribute(
    "href",
    "/themes/code",
  );
  await wish.fill("Náš tým s kulatými fotkami");
  await dialog(page).getByRole("button", { name: "Pokračovat s AI" }).click();
  await expect(page).toHaveURL(/\/themes\/edit$/);
  await expect(page.locator("textarea")).toHaveValue(
    "Vytvoř novou sekci pro moje stránky: Náš tým s kulatými fotkami",
  );
});

test("a new section does not carry on a change that waits for its review", async ({ page }) => {
  const waiting = version(2, { status: "ready" });
  const s = await open(page, {
    home: home(ready),
    versions: [live, waiting],
    runs: [run(1, { revision_id: waiting.id, test_goal: null })],
    answer: library({}),
  });
  await dialog(page).getByRole("button", { name: "Make your own" }).click();
  await dialog(page)
    .getByRole("textbox", { name: "What should the section show?" })
    .fill("Our team");
  await dialog(page).getByRole("button", { name: "Continue with AI" }).click();
  await expect(page.locator("textarea")).toHaveValue("Make a new section for my pages: Our team");
  await expect(page.getByRole("article").filter({ hasText: "Request 1" })).toHaveCount(0);
  await page.getByRole("button", { name: "Send" }).click();
  await expect.poll(() => s.sent.length).toBe(1);
  expect(s.sent[0]?.body).not.toHaveProperty("continues_run_id");
});

test("new sections made before a newer change are prepared again, not published", async ({
  page,
}) => {
  const now = version(3, { status: "published", active: true, change: "upload" });
  const old = version(2, { status: "ready", change: "components", parent_id: live.id });
  const s = await admin(page, {
    versions: [now, old, version(1, { status: "superseded" })],
    answer: async (path) =>
      path === "POST /admin/v1/themes/revisions/components"
        ? { status: 201, json: { ...old, id: id("a", 4), number: 4, status: "building" } }
        : undefined,
  });
  await page.goto("/themes");
  await page.getByText("Show all versions (3)").click();
  await page.getByRole("button", { name: "Actions: Version 2" }).click();
  await page.getByRole("menuitem", { name: "Publish" }).click();
  await page
    .getByRole("dialog", { name: "Version 2 is out of date" })
    .getByRole("button", { name: "Prepare again" })
    .click();
  await expect
    .poll(() => s.sent.map((x) => x.path))
    .toEqual(["/admin/v1/themes/revisions/components"]);
});
