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
const picture = () => page.getByLabel("Upload image");
const shows = (text: string) => expect(page.getByTestId("preview-state")).toHaveText(text);
const OUTDATED = "This preview is out of date. Press Preview to see the current state.";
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
  await expect(page.getByText(`Empty shows: ${before}`)).toBeVisible();
  await expect(button("Publish")).toBeDisabled();

  await heading().fill("Teplo na zimu");
  await picture().setInputFiles({
    name: "banner.png",
    mimeType: "image/png",
    buffer: pngFixture(1200, 900),
  });
  await expect(page.getByLabel("Picture description")).toBeVisible();
  await page.getByLabel("Picture description").fill("Vlněná čepice");
  await page.getByRole("tab", { name: "Slovak" }).click();
  await expect(heading()).toHaveAccessibleDescription(
    "Shoppers in this language see the text of another language until you fill this in.",
  );
  await heading().fill("Teplo na zimu po slovensky");

  const frame = page.locator('iframe[title="Preview"]');
  await expect(async () => {
    await button("Preview").click();
    await expect(frame.contentFrame().getByRole("heading", { level: 1 })).toHaveText(
      "Teplo na zimu po slovensky",
      { timeout: 5_000 },
    );
  }).toPass({ timeout: 45_000 });
  await expect(button("Preview")).toBeFocused();
  await shows("Shop language: Slovak. Your changes, not published yet.");
  await expect(frame.contentFrame().getByRole("img", { name: "Vlněná čepice" })).toBeVisible();
  expect(await hero(), "shoppers still see the old page").toBe(before);
  await expectAccessible(page, "home page editor");

  await heading().fill("Teplo na zimu SK");
  await shows(OUTDATED);
  await heading().fill("Teplo na zimu po slovensky");
  await button("Publish").focus();
  await page.keyboard.press("Enter");
  await expect(page.getByText("The home page is live.")).toBeVisible();
  await expect(button("Publish")).toBeFocused();
  await shows("Shop language: Slovak. This is what shoppers see now.");
  await live("Teplo na zimu");
  await live("Teplo na zimu po slovensky", "/sk");
});

test("a refused picture is explained and leaves the focus on the field", async () => {
  const chosen = page.getByLabel("Choose image");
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
});

test("an earlier version is put back by keyboard", async () => {
  await page.getByRole("tab", { name: "Czech" }).click();
  await heading().fill("Jaro");
  await heading().press("Enter");
  await live("Jaro");
  await expect(heading()).toBeFocused();
  await expect(heading()).toHaveValue("Jaro");
  await shows(OUTDATED);

  const history = page.getByRole("main").locator("summary").filter({ hasText: "Earlier versions" });
  await history.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("listitem").filter({ hasText: "Jaro" })).toContainText("Live now");
  const putBack = button(/^Put back the version from/).first();
  await putBack.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByText("The earlier version is live again.")).toBeVisible();
  await expect(page.locator(":focus")).toHaveAccessibleName(/^Put back the version from/);
  await live("Teplo na zimu");
});

test("a draft somebody else saved in the meantime is not published, and the text stays", async () => {
  const before = await hero();
  await heading().fill("Moje verze");
  await page.route("**/admin/v1/home/publish", async (route) => {
    sql(
      `UPDATE home_versions SET id = platform.uuid_v7() WHERE number IS NULL AND tenant_id = ${TENANT}`,
    );
    await route.continue();
    await page.unroute("**/admin/v1/home/publish");
  });
  await button("Publish").click();
  await expect(page.getByRole("main").getByRole("alert")).toContainText(
    "Somebody else saved the home page in the meantime.",
  );
  await expect(heading()).toHaveValue("Moje verze");
  await expect(button("Publish")).toBeFocused();
  expect(await hero()).toBe(before);

  await button("Publish").click();
  await live("Moje verze");
  await heading().fill("Teplo na zimu");
  await button("Publish").click();
  await live("Teplo na zimu");
});

test("the page fits a phone", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await tooWide(page)).toEqual([]);
  await expectAccessible(page, "home page editor on a phone");
  await page.setViewportSize({ width: 1280, height: 860 });
});

test("a running A/B test of the hero locks it, and its winner replaces an open draft", async () => {
  await heading().fill("Rozepsané");
  const id = startHeroTest("Vítěz");
  await button("Publish").click();
  await expect(
    page.getByText("An A/B test of the banner is running", { exact: true }),
  ).toBeVisible();
  await expect(button("Publish")).toBeFocused();
  await expect(heading()).not.toBeEditable();
  await expect(button("Publish")).toBeDisabled();
  await expectAccessible(page, "locked home page editor");
  expect(await hero()).toBe("Teplo na zimu");

  const other = await page.context().newPage();
  await other.goto(`/experiments/${id}`);
  const publishText = { name: "Publish the new text for everyone", exact: true };
  await other.getByRole("button", publishText).click();
  await other.getByRole("dialog").getByRole("button", publishText).click();
  await live("Vítěz");
  await other.close();

  await heading().focus();
  await comeBack();
  await expect(page.getByText("The winner of an A/B test is live")).toBeVisible();
  await expect(heading()).toBeFocused();
  await button("Show the live banner").click();
  await expect(heading()).toBeFocused();
  await expect(heading()).toHaveValue("Vítěz");
  expect(await hero()).toBe("Vítěz");
});
