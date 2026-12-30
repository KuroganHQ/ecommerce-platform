import { expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  createTenant,
  eventually,
  expectAccessible,
  magicLink,
  openPage,
  run,
  sql,
  tooWide,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const slug = `page-editor-${run}`;
const owner = `page-editor-owner-${run}@example.test`;
let page: Page;
let shop = "";

const button = (name: string | RegExp) => page.getByRole("button", { name, exact: true });
const section = (id: string) => page.locator(`[data-section="${id}"]`);
const opened = (id: string) => section(id).getByRole("button", { expanded: true });
const state = () => page.getByTestId("save-state");
const saved = () =>
  expect(state()).toHaveText("Draft saved. Shoppers do not see it yet.", { timeout: 30_000 });
const frame = () => page.locator('iframe[title="Preview"]').contentFrame();
const inShop = async (path: string) => {
  const answer = await page.request.get(`${shop}${path}`);
  const html = await answer.text();
  const titles = [...html.matchAll(/<h1[^>]*>([^<]*)<\/h1>/g)].map((m) => m[1]);
  return { status: answer.status(), html, titles };
};
const body = () => section("page-text").getByRole("textbox", { name: "Body text", exact: true });
const publish = async (name = "Publish changes") => {
  await expect(page.getByText("The page is published.")).toHaveCount(0);
  await button(name).click();
  await expect(page.getByText("The page is published.")).toBeVisible();
};

test.beforeAll(async ({ browser }) => {
  createTenant(slug, `Pages ${run}`, owner);
  page = await (await testContext(browser)).newPage();
  await useEnglish(page);
  await page.goto("/login");
  const since = new Date(Date.now() - 1000);
  await page.getByLabel("Email").fill(owner);
  await button("Email me a sign-in link").click();
  await page.goto(await magicLink(owner, since));
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
  shop = `http://${slug}.localhost:${new URL(page.url()).port}`;
});

test.afterAll(async () => {
  await page.context().close();
});

test("a new page starts from a template and nobody else sees it", async () => {
  await openPage(page, "Online store", "Pages");
  const rows = page.getByRole("table", { name: "Pages", exact: true }).getByRole("row");
  await expect(rows.nth(1)).toContainText("Home page");
  await expect(rows.nth(1)).toContainText("Published");
  await expectAccessible(page, "list of pages");
  await page.getByRole("link", { name: "New page", exact: true }).first().click();
  await expect(page.getByRole("radio", { name: /^About us/ })).toBeChecked();
  await expect(page.getByRole("textbox", { name: "Title" })).toHaveValue("O nás");
  await expectAccessible(page, "new page");
  await page.getByRole("textbox", { name: "Title" }).fill("Naše dílna");
  await button("Create page").click();

  await expect(page.getByRole("heading", { name: "Naše dílna", level: 1 })).toBeVisible();
  await expect(frame().getByRole("heading", { level: 1 })).toHaveText("Naše dílna");
  await expect(frame().getByRole("heading", { name: "Jak jsme začali" })).toBeVisible();
  await expect(page.getByTestId("preview-state")).toContainText("Your changes, not published yet.");
  expect((await inShop("/pages/nase-dilna")).status).toBe(404);
  await expectAccessible(page, "page editor");
});

test("a click in the preview opens the section, and the text is edited in place", async () => {
  await frame().getByRole("heading", { name: "Jak jsme začali" }).click();
  await expect(opened("s-story")).toBeVisible();
  await expect(section("s-story").getByRole("textbox", { name: "Heading" })).toBeFocused();
  await frame().getByText("Sem napište, kdo jste").click();
  await expect(opened("page-text")).toBeVisible();
  await expect(body()).toBeFocused();
  await body().fill("Šijeme batohy v Brně.");
  await saved();
  await expect(frame().getByText("Šijeme batohy v Brně.")).toBeVisible();

  await frame().getByRole("heading", { level: 1 }).click();
  const title = page.locator('[data-part="title"] input');
  await expect(title).toBeFocused();
  await title.fill("Kdo jsme");
  await publish("Publish page");
  await expect(page.getByRole("heading", { name: "Kdo jsme", level: 1 })).toBeVisible();
  const live = await inShop("/pages/kdo-jsme");
  expect(live.status).toBe(200);
  expect(live.titles).toEqual(["Kdo jsme"]);
  expect(live.html).toContain("Šijeme batohy v Brně.");
  await expect(state()).toHaveText("Shoppers see all your changes.");
});

test("a change of a published page waits until it is published, and can be put back", async () => {
  await body().fill("Šijeme batohy v Praze.");
  await saved();
  expect((await inShop("/pages/kdo-jsme")).html).toContain("v Brně");
  await openPage(page, "Online store", "Pages");
  const row = page.getByRole("row").filter({ hasText: "Kdo jsme" });
  await expect(row).toContainText("Changes not published");
  await row.getByRole("link").click();
  await publish();
  await eventually(async () => (await inShop("/pages/kdo-jsme")).html.includes("v Praze"));

  await page.locator("#home-history summary").click();
  await page
    .getByRole("button", { name: /^Put back the version from/ })
    .first()
    .click();
  await expect(page.getByText("The earlier version is live again.")).toBeVisible();
  await eventually(async () => (await inShop("/pages/kdo-jsme")).html.includes("v Brně"));
});

test("a banner takes over the only h1, and gives it back when it is removed", async () => {
  await button("Add section").click();
  await page.getByRole("dialog").getByRole("button", { name: "Main banner", exact: true }).click();
  await expect(opened("hero")).toBeVisible();
  const heading = section("hero").getByRole("textbox", { name: "Heading", exact: true });
  await expect(heading).toHaveAccessibleDescription(/^Empty shows: Kdo jsme/);
  await heading.fill("Batohy na celý život");
  await saved();
  await publish();
  await eventually(async () => (await inShop("/pages/kdo-jsme")).titles[0] !== "Kdo jsme");
  expect((await inShop("/pages/kdo-jsme")).titles).toEqual(["Batohy na celý život"]);

  await button("More actions: Main banner").click();
  await page.getByRole("menuitem", { name: "Remove" }).click();
  await button("Remove").click();
  await saved();
  await expect(frame().getByRole("heading", { level: 1 })).toHaveText("Kdo jsme");
  await button("Discard draft").click();
  await page.getByRole("dialog").getByRole("button", { name: "Discard draft" }).click();
  await expect(section("hero")).toBeVisible();
});

test("a page can wait for its day and can be taken out of the shop", async () => {
  await button("Take out of the shop").click();
  await page.getByRole("dialog").getByRole("button", { name: "Take out of the shop" }).click();
  await expect(page.getByText("The page is out of the shop.")).toBeVisible();
  await eventually(async () => (await inShop("/pages/kdo-jsme")).status === 404);
  await button("Publish later").click();
  await page.getByLabel("Publish on").fill("2999-01-01T08:00");
  await button("Publish on this date").click();
  await expect(page.getByText("Scheduled", { exact: true })).toBeVisible();
  await expect(state()).toContainText("Shoppers will see the page from");
  await button("Change the date").click();
  await page.getByLabel("Publish on").fill("2998-01-01T08:00");
  await button("Publish on this date").click();
  await expect(state()).toContainText("2998");
  expect((await inShop("/pages/kdo-jsme")).status).toBe(404);
});

test("a page from before looks as it did, and the editor fits a phone", async () => {
  const tenant = `(SELECT id FROM platform.tenants WHERE slug = '${slug}')`;
  const blocks = JSON.stringify([
    { type: "heading", text: "Doručení", level: 2 },
    { type: "rich_text", html: "<p>Do dvou dnů.</p>" },
  ]);
  const id = sql(
    `INSERT INTO pages (tenant_id, kind, status, published_at) VALUES (${tenant}, 'page', 'published', now()) RETURNING id`,
  ).split("\n")[0];
  sql(
    `INSERT INTO page_translations (tenant_id, page_id, locale, title, slug, blocks) VALUES (${tenant}, '${id}', 'cs', 'Doprava', 'doprava', '${blocks}')`,
  );
  const live = await inShop("/pages/doprava");
  expect(live.titles).toEqual(["Doprava"]);
  expect(live.html).toContain("Do dvou dnů.");

  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`/content/pages/${id}`);
  await expect(opened("page-text")).toBeVisible();
  await expect(section("page-text").getByLabel("Heading text")).toHaveValue("Doručení");
  await expect(state()).toHaveText("Shoppers see all your changes.");
  await expect(button("Publish changes")).toBeDisabled();
  expect(await tooWide(page)).toEqual([]);
  await expectAccessible(page, "page editor on a phone");
});
