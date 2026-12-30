import { expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  createTenant,
  eventually,
  expectAccessible,
  magicLink,
  openPage,
  pngFixture,
  run,
  sql,
  tooWide,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const slug = `home-page-${run}`;
const owner = `home-page-owner-${run}@example.test`;
const TENANT = `(SELECT id FROM platform.tenants WHERE slug = '${slug}')`;
let page: Page;
let shop = "";

const heading = () => page.getByRole("textbox", { name: "Heading", exact: true });
const button = (name: string | RegExp) => page.getByRole("button", { name, exact: true });
const banner = () => page.locator('[data-section="hero"]');
const picture = () => banner().getByLabel("Upload image");
const saved = () =>
  expect(page.getByTestId("save-state")).toHaveText("Draft saved. Shoppers do not see it yet.", {
    timeout: 30_000,
  });
const allLive = () =>
  expect(page.getByTestId("save-state")).toHaveText("Shoppers see all your changes.");
const frame = () => page.locator('iframe[title="Preview"]').contentFrame();
const comeBack = () => page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));
const hero = async (path = "/") => {
  const html = await (await page.request.get(`${shop}${path}`)).text();
  return /<h1[^>]*>([^<]*)<\/h1>/.exec(html)?.[1];
};
const live = (text: string, path = "/") => eventually(async () => (await hero(path)) === text);

function startHeroTest(title: string): string {
  const arms = JSON.stringify([
    { key: "control", weight: 50, config: {} },
    { key: "variant", weight: 50, config: { hero: { title: { cs: title } } } },
  ]);
  sql(
    `INSERT INTO experiments (tenant_id, name, version, arms) VALUES (${TENANT}, 'banner', 1, '${arms}')`,
  );
  sql(`UPDATE experiments SET status = 'running' WHERE tenant_id = ${TENANT}`);
  return sql(`SELECT id FROM experiments WHERE tenant_id = ${TENANT}`);
}

test.beforeAll(async ({ browser }) => {
  createTenant(slug, `Home ${run}`, owner);
  sql(`UPDATE markets SET locales = '{cs,sk,en}' WHERE tenant_id = ${TENANT}`);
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

test("the owner sees the hero in the shop before shoppers do, in each language", async () => {
  const before = await eventually(() => hero());
  await openPage(page, "Online store", "Home page");
  await button(/^Main banner/).click();
  await expect(heading()).toHaveAccessibleDescription(new RegExp(`^Empty shows: ${before}`));
  await expect(button("Publish")).toBeDisabled();

  await heading().fill("Teplo na zimu");
  await picture().setInputFiles({
    name: "banner.png",
    mimeType: "image/png",
    buffer: pngFixture(1200, 900),
  });
  await page.getByLabel("Picture description").fill("Vlněná čepice");
  await saved();
  await expect(frame().getByRole("heading", { level: 1 })).toHaveText("Teplo na zimu");
  await expect(frame().getByRole("img", { name: "Vlněná čepice" })).toBeVisible();

  await page.getByRole("tab", { name: "Slovak" }).click();
  await expect(heading()).toHaveAccessibleDescription(
    /^Shoppers in this language see the text of another language until you fill this in\./,
  );
  await heading().fill("Teplo na zimu po slovensky");
  await saved();
  await expect(frame().getByRole("heading", { level: 1 })).toHaveText("Teplo na zimu po slovensky");
  await expect(heading()).toBeFocused();
  await expect(page.getByTestId("preview-state")).toContainText("Your changes, not published yet.");
  expect(await hero(), "shoppers still see the old page").toBe(before);
  await expectAccessible(page, "home page editor");

  await button("Publish").focus();
  await page.keyboard.press("Enter");
  await expect(page.getByText("The home page is live.")).toBeVisible();
  await expect(button("Publish")).toBeFocused();
  await allLive();
  await live("Teplo na zimu");
  await live("Teplo na zimu po slovensky", "/sk");
});

test("a new section goes live with its picture described, and out again when hidden", async () => {
  await button("Add section").click();
  await page.getByRole("dialog").getByRole("button", { name: "Text and picture" }).click();
  await page.getByRole("tab", { name: "Czech" }).click();
  await heading().fill("Naše dílna");
  await page
    .getByRole("textbox", { name: "Text", exact: true })
    .fill("Šijeme doma.\nOd roku 1990.");
  await page
    .locator("#home-list > li")
    .last()
    .getByLabel("Upload image")
    .setInputFiles({
      name: "dilna.png",
      mimeType: "image/png",
      buffer: pngFixture(800, 600),
    });
  await saved();
  await expect(frame().getByRole("heading", { name: "Naše dílna" })).toBeVisible();

  await button("Publish").click();
  await expect(page.getByTestId("save-state")).toHaveText(
    "This did not work. Text and picture: Naše dílna: Describe the picture, or tick that it is only decoration.",
  );
  await page.getByText("Only decoration", { exact: true }).last().click();
  await saved();
  await button("Publish").click();
  await allLive();
  const home = async () => (await page.request.get(`${shop}/`)).text();
  await eventually(async () => (await home()).includes("Naše dílna"));

  await button("More actions: Text and picture: Naše dílna").click();
  await page.getByRole("menuitem", { name: "Hide" }).click();
  await saved();
  await button("Publish").click();
  await allLive();
  await eventually(async () => !(await home()).includes("Naše dílna"));
  await button(/^Main banner/).click();
});

test("a component of the theme goes live with a picture, a link and a text per language", async () => {
  await button("Add section").click();
  await page.getByRole("dialog").getByRole("button", { name: "Columns" }).click();
  const row = page.locator("#home-list > li").last();
  await saved();
  await expect(row, "nothing to show yet").toContainText("something it needs is not filled in yet");

  await row.getByRole("tab", { name: "Czech" }).click();
  await row.getByRole("textbox", { name: "Heading", exact: true }).fill("Proč u nás");
  await button("Add another: Columns").click();
  const item = row.locator("[data-item]").last();
  await item.getByRole("textbox", { name: "Heading", exact: true }).fill("Vlastní dílna");
  await item
    .getByRole("textbox", { name: "Text", exact: true })
    .fill("Šijeme doma.\nOd roku 1990.");
  await item.getByRole("textbox", { name: "Button text" }).fill("O nás");
  await item.getByRole("textbox", { name: "Button link" }).fill("javascript:alert(1)");
  await expect(page.getByTestId("save-state")).toHaveText(
    "Not saved. Columns: Proč u nás: Links must be a shop path /… or an https:, mailto: or tel: address.",
  );
  await item.getByRole("textbox", { name: "Button link" }).fill("/blog");
  await item.getByLabel("Upload image").setInputFiles({
    name: "sloupec.png",
    mimeType: "image/png",
    buffer: pngFixture(800, 600),
  });
  await item.getByRole("textbox", { name: "Picture description" }).fill("Šicí stroj");
  await row.getByRole("tab", { name: "Slovak" }).click();
  await item.getByRole("textbox", { name: "Heading", exact: true }).fill("Vlastná dielňa");
  await saved();
  await expect(frame().getByRole("img", { name: "Šicí stroj" })).toBeVisible();

  await button("Publish").click();
  await allLive();
  const home = async (path: string) => (await page.request.get(`${shop}${path}`)).text();
  const html = await eventually(async () => {
    const now = await home("/");
    return now.includes("Vlastní dílna") && now;
  });
  expect(html).toMatch(/<h2[^>]*>Proč u nás<\/h2>/);
  expect(html).toContain('<p class="leading-relaxed text-muted-foreground">Od roku 1990.</p>');
  expect(html).toMatch(/<a href="\/blog"[^>]*>\s*O nás/);
  expect(html).toMatch(/<img[^>]*alt="Šicí stroj"/);
  await eventually(async () => (await home("/sk")).includes("Vlastná dielňa"));
  await expectAccessible(page, "a component in the home page editor");
  await button(/^Main banner/).click();
});

test("a refused picture is explained and leaves the focus on the field", async () => {
  const chosen = banner().getByLabel("Choose image");
  const before = await chosen.inputValue();
  await picture().focus();
  await picture().setInputFiles({
    name: "notes.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("not a picture"),
  });
  await expect(page.getByRole("main").getByRole("alert")).toBeVisible();
  await expect(picture()).toBeFocused();
  await expect(chosen).toHaveValue(before);

  await picture().setInputFiles({
    name: "other.png",
    mimeType: "image/png",
    buffer: pngFixture(800, 600),
  });
  await expect(chosen).not.toHaveValue(before);
  await expect(picture()).toBeFocused();
  await chosen.selectOption(before);
  await saved();
});

test("an earlier version is put back by keyboard, a draft is discarded", async () => {
  await page.getByRole("tab", { name: "Czech" }).click();
  await heading().fill("Jaro");
  await heading().press("Enter");
  await live("Jaro");
  await expect(heading()).toBeFocused();
  await allLive();

  const history = page.getByRole("main").locator("summary").filter({ hasText: "Earlier versions" });
  await history.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("listitem").filter({ hasText: "Live now" })).toContainText("Jaro");
  const putBack = button(/^Put back the version from/).first();
  await putBack.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByText("The earlier version is live again.")).toBeVisible();
  await live("Teplo na zimu");
  await expect(heading()).toHaveValue("Teplo na zimu");

  await heading().fill("Omyl");
  await saved();
  await button("Discard draft").click();
  await page.getByRole("dialog").getByRole("button", { name: "Discard draft" }).click();
  await expect(heading()).toHaveValue("Teplo na zimu");
  await allLive();
});

test("the page fits a phone", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await tooWide(page)).toEqual([]);
  await expectAccessible(page, "home page editor on a phone");
  await page.setViewportSize({ width: 1280, height: 860 });
});

test("a running A/B test of the hero locks only the hero, and its winner is announced", async () => {
  const id = startHeroTest("Vítěz");
  await heading().fill("Rozepsané");
  await expect(
    page.getByText("An A/B test of the banner is running", { exact: true }),
  ).toBeVisible();
  await expect(heading()).not.toBeEditable();
  await button("Move down: Categories: Large cards").click();
  await saved();
  await expectAccessible(page, "locked home page editor");

  const other = await page.context().newPage();
  await other.goto(`/experiments/${id}`);
  const publishText = { name: "Publish the new text for everyone", exact: true };
  await other.getByRole("main").getByRole("button", { name: "More actions" }).click();
  await other.getByRole("menuitem", { name: "Use version B for everyone" }).click();
  await other.getByRole("dialog").getByRole("button", publishText).click();
  await live("Vítěz");
  await other.close();

  await comeBack();
  await expect(page.getByText("The winner of an A/B test is live")).toBeVisible();
  await button("Load the saved version").click();
  await expect(heading()).toHaveValue("Vítěz");
  await expect(page.locator("#home-list > li").nth(1)).toContainText("Small tiles");
});
