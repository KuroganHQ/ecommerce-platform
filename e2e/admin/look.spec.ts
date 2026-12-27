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

const slug = `look-${run}`;
const owner = `look-owner-${run}@example.test`;
const TENANT = `(SELECT id FROM platform.tenants WHERE slug = '${slug}')`;
const PAGE = "Colours, fonts and corners";
const PUBLISHED = "Published. Shoppers see it within seconds.";
const DRAFT = "Your changes, not published yet.";
const LIVE = "This is what shoppers see now.";
let page: Page;
let shop = "";

const button = (name: string | RegExp) => page.getByRole("button", { name, exact: true });
const buy = () => page.getByRole("textbox", { name: "Buy button", exact: true });
const state = (text: string) => expect(page.getByTestId("preview-state")).toHaveText(text);
const frame = () => page.locator('iframe[title="Preview"]').contentFrame();
const previewed = (variable: string) =>
  frame()
    .locator("html")
    .evaluate((html, name) => getComputedStyle(html).getPropertyValue(name).trim(), variable);
const previews = (value: string, variable = "--color-buy") =>
  expect.poll(() => previewed(variable)).toBe(value);
const home = async () => (await page.request.get(`${shop}/`)).text();
const inShop = (value: string) =>
  eventually(async () => (await home()).includes(`--color-buy:${value};`));
const publishedElsewhere = (color: string) =>
  sql(`INSERT INTO theme_looks (tenant_id, number, revision_id, tokens, created_by)
       SELECT tenant_id, number + 1, revision_id,
              jsonb_set(tokens, '{colors,foreground}', '"${color}"'), 'system'
       FROM theme_looks WHERE tenant_id = ${TENANT} ORDER BY number DESC LIMIT 1`);
const comeBack = () => page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));

test.beforeAll(async ({ browser }) => {
  createTenant(slug, `Look ${run}`, owner);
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

test("the owner sees a colour while typing and shoppers see it after publishing", async () => {
  await openPage(page, "Online store", PAGE);
  await expect(buy()).toHaveValue("#2448c9");
  await state(LIVE);
  await expect(button("Publish")).toBeDisabled();
  await expect(page.getByText(/does not use: Background of a sale price\./)).toBeVisible();

  await buy().fill("#7a1f1f");
  await previews("#7a1f1f");
  await state(DRAFT);
  await page.getByLabel("Products and boxes").fill("2px");
  await previews("2px", "--radius-lg");
  await page.getByLabel("Headings", { exact: true }).selectOption({ label: "Georgia" });
  await previews('Georgia, "Times New Roman", serif', "--font-display");
  await buy().fill("#7a1");
  await expect(page.getByText("Use a colour code like #2448c9.")).toBeVisible();
  await expect(button("Publish")).toBeDisabled();
  await previews("#7a1f1f");
  await buy().fill("#7a1f1f");
  const before = await home();
  expect(before, "shoppers do not see what is only typed").not.toContain("#7a1f1f");
  expect(before, "a live shop never has the preview script").not.toContain("look-preview");
  expect((await page.request.get(`${shop}/_p/look-preview.js`)).status()).toBe(404);
  await expectAccessible(page, "colours, fonts and corners");

  await buy().press("Enter");
  await expect(page.getByText(PUBLISHED)).toBeVisible();
  await expect(buy()).toBeFocused();
  await state(LIVE);
  await inShop("#7a1f1f");
  expect(await home()).not.toContain("look-preview");
});

test("a page opened in the preview shows the typed colours too", async () => {
  await buy().fill("#0b5d3b");
  await frame().locator("main a[href^='/']").first().press("Enter");
  await previews("#0b5d3b");
  await button("Discard changes").click();
  await expect(button("Publish")).toBeFocused();
  await previews("#7a1f1f");
});

test("a pair that is hard to read is named and cannot be published", async () => {
  await buy().fill("#309900");
  const pair = "Text of the buy button on Buy button: contrast 3.69, at least 4.5 is needed";
  await expect(buy()).toHaveAccessibleDescription(pair);
  await expect(page.getByRole("listitem").filter({ hasText: pair })).toBeVisible();
  await expect(button("Publish")).toBeDisabled();
  await buy().press("Enter");
  await page.getByLabel("Text", { exact: true }).first().fill("#cccccc");
  await expect(
    page.getByRole("listitem").filter({ hasText: /^Text on Page background/ }),
  ).toBeVisible();
  await button("Discard changes").click();
  await expect(page.getByRole("listitem").filter({ hasText: "at least" })).toHaveCount(0);
  expect(await home()).toContain("--color-buy:#7a1f1f;");
});

test("the name and logo page shows the new colours without a reload", async () => {
  const preview = page.getByTestId("brand-preview");
  await openPage(page, "Settings", "Shop", "Name and logo");
  await expect(preview).toHaveCSS("color", "rgb(17, 19, 23)");
  await openPage(page, "Online store", PAGE);
  await page.getByLabel("Text", { exact: true }).first().fill("#402020");
  await button("Publish").click();
  await expect(page.getByText(PUBLISHED).first()).toBeVisible();
  await openPage(page, "Settings", "Shop", "Name and logo");
  await expect(preview).toHaveCSS("color", "rgb(64, 32, 32)");
});

test("an earlier look goes live again from the history", async () => {
  await openPage(page, "Online store", PAGE);
  await page.getByText("Earlier versions").click();
  const looks = page.getByRole("region", { name: "Earlier versions" }).getByRole("listitem");
  await expect(looks).toHaveCount(3);
  await expect(looks.first()).toContainText("Live now");
  await expect(looks.first()).toContainText(owner);
  await expect(looks.last()).not.toContainText("@");
  const corner = page.getByLabel("Products and boxes");
  await corner.fill("4px");
  await buy().fill("#101010");
  await buy().fill("#7a1f1f");
  await button("Put back look 1").press("Enter");
  await expect(page.getByText("The earlier look is live again.")).toBeVisible();
  await expect(looks).toHaveCount(4);
  await expect(buy()).toHaveValue("#2448c9");
  await previews("#2448c9");
  await inShop("#2448c9");
  await expect(corner, "an unpublished change survives the restore").toHaveValue("4px");
  await button("Discard changes").click();
});

test("a look somebody else published is not overwritten unseen", async () => {
  const text = page.getByLabel("Text", { exact: true }).first();
  const start = await text.inputValue();
  await text.fill("#202020");
  await text.fill(start);
  await buy().fill("#7a1f1f");
  publishedElsewhere("#303030");
  await button("Publish").click();
  const alert = page.getByRole("alert").filter({ hasText: "changed in the meantime" });
  await expect(alert).toBeVisible();
  await expect(button("Publish")).toBeDisabled();
  await button("Continue with my changes").press("Enter");
  await expect(alert).toHaveCount(0);
  await expect(button("Publish")).toBeFocused();
  await expect(buy()).toHaveValue("#7a1f1f");
  await expect(text, "tried and put back is not a change").toHaveValue("#303030");
  await button("Publish").press("Enter");
  await inShop("#7a1f1f");
  expect(await home()).toContain("--color-foreground:#303030;");
});

const pendingPublish = async () => {
  let answer = () => {};
  const held = new Promise<void>((resolve) => {
    answer = resolve;
  });
  const url = "**/admin/v1/themes/look";
  await page.route(url, async (route) => {
    if (route.request().method() === "POST") await held;
    await route.continue();
  });
  const post = (r: { url(): string; method(): string }) =>
    r.url().endsWith("/themes/look") && r.method() === "POST";
  const asked = page.waitForRequest(post);
  await button("Publish").press("Enter");
  await asked;
  return async () => {
    const answered = page.waitForResponse((r) => post(r.request()));
    answer();
    await answered;
    await page.unroute(url);
  };
};

test("what the owner types while a publish is pending stays", async () => {
  await page.reload();
  await buy().fill("#0b5d3b");
  const answer = await pendingPublish();
  await buy().fill("#7a1f1f");
  await page.getByLabel("Products and boxes").fill("4px");
  await answer();
  await expect(button("Publish")).toHaveAttribute("aria-busy", "false");
  await expect(buy(), "also when it is the value from before").toHaveValue("#7a1f1f");
  await expect(page.getByLabel("Products and boxes")).toHaveValue("4px");
  await state(DRAFT);
  await expect(page.getByText("changed in the meantime")).toHaveCount(0);
  await inShop("#0b5d3b");
  await button("Publish").press("Enter");
  await state(LIVE);
  await inShop("#7a1f1f");
});

test("a publish that answers after a change of shop leaves the other shop alone", async () => {
  createTenant(`${slug}-b`, "Other shop", owner);
  await page.reload();
  await buy().fill("#0b5d3b");
  const answer = await pendingPublish();
  await button(/^Shop: /).click();
  await page.getByRole("menuitem", { name: "Other shop", exact: true }).click();
  await expect(page).toHaveURL("/");
  await openPage(page, "Online store", PAGE);
  await expect(buy()).toHaveValue("#2448c9");
  await page.getByLabel("Small parts").fill("3px");
  await answer();
  await inShop("#0b5d3b");
  expect(await page.getByText(PUBLISHED).count(), "a wrong toast would leave by itself").toBe(0);
  await expect(buy()).toHaveValue("#2448c9");
  await expect(page.getByLabel("Small parts")).toHaveValue("3px");
  await state(DRAFT);
  await button(/^Shop: /).click();
  await page.getByRole("menuitem", { name: `Look ${run}`, exact: true }).click();
});

test("a test of the whole theme locks the page and says why", async () => {
  await openPage(page, "Online store", PAGE);
  const arms = JSON.stringify([
    { key: "control", weight: 50, config: {} },
    { key: "variant", weight: 50, config: {} },
  ]);
  sql(`INSERT INTO experiments (tenant_id, name, version, arms, theme_arm, theme_revision_id,
                                status, started_at)
       SELECT tenant_id, 'new-theme', 1, '${arms}', 'variant', revision_id, 'running', now()
       FROM theme_active WHERE tenant_id = ${TENANT}`);
  await comeBack();
  const alert = page.getByRole("alert").filter({ hasText: "A/B test of the whole theme" });
  await expect(alert).toContainText("after the test new-theme ends");
  await expect(alert.getByRole("link", { name: "Open the test" })).toBeVisible();
  await expect(buy()).not.toBeEditable();
  await expect(button("Publish")).toBeDisabled();
  await expectAccessible(page, "a locked look");
  sql(`DELETE FROM experiments WHERE tenant_id = ${TENANT}`);
  await comeBack();
  await expect(alert).toHaveCount(0);
  await expect(buy()).toBeEditable();
});

test("a theme version cannot be published before the page knows its colours", async () => {
  const id = crypto.randomUUID();
  const list = "**/admin/v1/themes/revisions";
  await page.route(list, async (route) => {
    const response = await route.fetch();
    const { items } = await response.json();
    const waiting = { id, number: 99, active: false, status: "ready", change: "upload" };
    const version = { ...items[0], ...waiting, origin: "custom", published_at: null };
    await route.fulfill({ response, json: { items: [version, ...items] } });
  });
  let answer = (_: { status: number; tokens?: object }) => {};
  await page.route(`${list}/${id}`, async (route) => {
    const { status, tokens } = await new Promise<{ status: number; tokens?: object }>((resolve) => {
      answer = resolve;
    });
    const response = await route.fetch();
    await route.fulfill({
      response,
      status,
      json: { code: "not_found", tokens, lost_sections: [] },
    });
  });
  const dialog = page.getByRole("dialog");
  const confirm = dialog.getByRole("button", { name: "Publish" });
  const sentence = "This version has other colours, fonts or corners than your shop has now.";
  const ask = async () => {
    await page.goto("/themes");
    const asked = page.waitForRequest(`${list}/${id}`);
    await button("Publish").first().click();
    await asked;
    await expect(confirm).toBeDisabled();
  };

  await ask();
  answer({ status: 200, tokens: { colors: { buy: "#010203" }, fonts: {}, radius: {} } });
  await expect(confirm).toBeEnabled();
  await expect(dialog).toContainText(sentence);
  await expect(dialog).toContainText("come back when you go back to the version your shop has now");

  await ask();
  answer({ status: 404 });
  await expect(confirm).toBeEnabled();
  await expect(dialog).not.toContainText(sentence);

  await dialog.getByRole("button", { name: "Cancel" }).click();
  await page.unroute(`${list}/${id}`);
  await page.unroute(list);
  await openPage(page, "Online store", PAGE);
});

test("the page works on a phone", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await buy().fill("#402080");
  await button("Preview").click();
  await expect(page.getByRole("heading", { name: "Preview" })).toBeFocused();
  await previews("#402080");
  expect(await tooWide(page)).toEqual([]);
  await expectAccessible(page, "colours, fonts and corners on a phone");
  await button("Publish").click();
  await inShop("#402080");
});

test("staff see the look and cannot change it", async () => {
  sql(`UPDATE staff_members SET role = 'staff' WHERE tenant_id = ${TENANT}`);
  await page.reload();
  await expect(page.getByText("Only owners and admins can change these settings.")).toBeVisible();
  await expect(buy()).not.toBeEditable();
  await expect(page.getByLabel("Headings", { exact: true })).toBeDisabled();
  await expect(button("Publish")).toHaveCount(0);
  await previews("#402080");
  await page.getByText("Earlier versions").click();
  await expect(page.getByText("Live now")).toBeVisible();
  await expect(button(/^Put back/)).toHaveCount(0);
});
