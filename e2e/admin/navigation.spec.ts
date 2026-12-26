import { readFileSync } from "node:fs";
import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, mainMenu, signInOwner, tooWide, useEnglish } from "./support.ts";

test.describe.configure({ mode: "serial" });

let page: Page;

test.beforeAll(async ({ browser }) => {
  page = await signInOwner(browser);
});

test.afterAll(async () => {
  await page.context().close();
});

const link = (name: string) => mainMenu(page).getByRole("link", { name, exact: true });
const crumbs = () => page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("listitem");
const openSections = () => mainMenu(page).locator('[aria-expanded="true"]');

test("only the current section shows its pages", async () => {
  await link("Orders").click();
  await expect(page).toHaveURL("/orders");
  await expect(link("Orders")).toHaveAttribute("aria-current", "page");
  await expect(openSections()).toHaveText(["Orders"]);

  await link("Discounts").click();
  await expect(page).toHaveURL("/sales");
  await expect(openSections()).toHaveText(["Discounts"]);
  await expect(link("Withdrawals")).toHaveCount(0);
  await link("Coupons").click();
  await expect(page.getByRole("heading", { name: "Coupons", level: 1 })).toBeVisible();
  await expect(crumbs()).toContainText(["Discounts", "Coupons"]);
  await expectAccessible(page, "shop menu");

  await page.goto("/settings/search");
  await expect(openSections()).toHaveText(["Online store"]);
});

test("settings replace the menu and lead back to the shop, by keyboard", async () => {
  await link("Settings").focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "Settings", level: 1 })).toBeVisible();
  await expect(link("All settings")).toBeFocused();
  await expect(link("Orders")).toHaveCount(0);
  await expect(openSections()).toHaveCount(0);

  await link("Payments and tax").click();
  await expect(page).toHaveURL("/settings/payments");
  await link("Team and security").click();
  await expect(page).toHaveURL("/staff");
  await expect(openSections()).toHaveText(["Team and security"]);
  await expect(crumbs()).toContainText(["Settings", "Team and security", "Staff"]);
  await expectAccessible(page, "settings topic");

  await link("Back to shop").focus();
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL("/");
  await expect(link("Home")).toBeFocused();
});

test("the overview lists every settings page by topic", async () => {
  await page.goto("/settings");
  const main = page.getByRole("main");
  await expect(main.getByRole("heading", { level: 2 })).toHaveText([
    "Shop",
    "Payments and tax",
    "Shipping",
    "Emails",
    "Team and security",
    "Integrations",
    "Import",
    "Assistant",
  ]);
  await expect(main.getByRole("link")).toHaveCount(22);
  await expect(main.getByRole("link", { name: "Account security" })).toHaveAttribute(
    "href",
    "/account/security",
  );
  await expectAccessible(page, "settings overview");
  await main.getByRole("link", { name: "Markets", exact: true }).click();
  await expect(page).toHaveURL("/markets");
  await expect(openSections()).toHaveText(["Shop"]);
});

test("a phone has four places in a bottom bar and the whole menu behind More", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/");
  const bar = page.getByRole("navigation", { name: "Quick navigation" });
  await expect(bar.getByRole("link")).toHaveText([/Home$/, /Orders$/, /Products$/, /Design$/]);
  await expect(bar.getByRole("link", { name: "Home", exact: true })).toHaveAttribute(
    "aria-current",
    "page",
  );
  const menuButton = bar.getByRole("button", { name: "More", exact: true });
  const drawer = page.getByRole("dialog");
  await menuButton.click();
  await link("Products").click();
  await expect(page).toHaveURL("/products");
  await expect(openSections()).toHaveText(["Products"]);
  await expectAccessible(page, "phone menu");
  await page.keyboard.press("Escape");
  await expect(menuButton).toBeFocused();
  await menuButton.click();
  await link("Categories").click();
  await expect(drawer).toHaveCount(0);
  await expect(page).toHaveURL("/categories");
  await menuButton.click();
  await link("Settings").click();
  await expect(link("All settings")).toBeFocused();
  await link("Emails").click();
  await link("Email branding").click();
  await expect(drawer).toHaveCount(0);
  await expect(page).toHaveURL("/settings/email-branding");
  await menuButton.click();
  await link("Back to shop").click();
  await expect(link("Home")).toHaveAttribute("aria-current", "page");
  await link("Home").click();
  await expect(drawer).toHaveCount(0);
  await page.goto("/products");
  await menuButton.click();
  await link("Customers").click();
  await expect(page).toHaveURL("/customers");
  await page.goBack();
  await expect(page).toHaveURL("/products");
  await expect(drawer).toHaveCount(0);
});

const NAMED =
  /^\/(settings|themes|content|analytics|insights|experiments|markets|staff|audit-log|feeds|imports|account|data\/(privacy|imports))/;

test("on a phone every page fits, and has the name the menu gives it", async () => {
  test.setTimeout(120_000);
  const nav = readFileSync(new URL("../../apps/admin/src/lib/nav.ts", import.meta.url), "utf8");
  const paths = [...nav.matchAll(/href: "(\/[^"]*)"/g)].map(([, path]) => path ?? "");
  expect(paths).toContain("/settings/emails");
  const wide: Record<string, string[]> = {};
  const renamed: Record<string, string> = {};
  const visit = async () => {
    const phone = await page.context().newPage();
    await phone.setViewportSize({ width: 390, height: 844 });
    for (let path = paths.pop(); path; path = paths.pop()) {
      await phone.goto(path);
      const main = phone.getByRole("main");
      await expect(main.getByRole("heading", { level: 1 }), path).toBeVisible();
      await phone.waitForLoadState("networkidle");
      await expect(main.getByText("Loading…"), path).toHaveCount(0);
      const title = await main.getByRole("heading", { level: 1 }).innerText();
      const trail = phone.getByRole("navigation", { name: "Breadcrumb" }).getByRole("listitem");
      const inMenu = (await trail.count()) > 0 ? await trail.last().innerText() : title;
      if (NAMED.test(path) && !title.endsWith(inMenu.replace(/^\/\s*/, "")))
        renamed[path] = `${inMenu} opens ${title}`;
      const width = await phone.evaluate(() => document.documentElement.scrollWidth);
      const found = await tooWide(phone);
      if (width > 390) found.push(`the page itself: ${width} px`);
      if (found.length > 0) wide[path] = found;
    }
    await phone.close();
  };
  await Promise.all([visit(), visit(), visit(), visit()]);
  expect(wide).toEqual({});
  expect(renamed).toEqual({});
});

for (const locale of ["sk", "cs", "en"])
  test(`the menu shows every name whole (${locale})`, async () => {
    const tab = await page.context().newPage();
    await tab.addInitScript((l) => localStorage.setItem("admin.locale", l), locale);
    await tab.setViewportSize({ width: 1280, height: 900 });
    const oneOfEachSection = [
      "/orders",
      "/products",
      "/customers",
      "/marketing/campaigns",
      "/sales",
    ]
      .concat("/themes", "/analytics", "/content/legal", "/settings/payments", "/settings/shipping")
      .concat("/settings/emails", "/data/privacy", "/feeds", "/imports", "/settings/ai");
    for (const path of oneOfEachSection) {
      await tab.goto(path);
      await expect(tab.locator("html")).toHaveAttribute("lang", locale);
      const names = tab.locator("aside nav a > span");
      await expect(names.first()).toBeVisible();
      const cut = await names.evaluateAll((all) =>
        all.filter((e) => e.scrollWidth > e.clientWidth + 1).map((e) => e.textContent),
      );
      expect(cut, path).toEqual([]);
    }
    await tab.close();
  });

test("a page that fails to load says so and comes back", async () => {
  const tab = await page.context().newPage();
  await useEnglish(tab);
  await tab.setViewportSize({ width: 1280, height: 900 });
  const menu = (name: string) => mainMenu(tab).getByRole("link", { name, exact: true });
  await tab.goto("/");
  const files = "**/assets/{Orders,Products}-*.js";
  await tab.route(files, (route) => route.abort());
  await menu("Orders").click();
  const failed = tab.getByRole("main").getByRole("alert");
  await expect(failed).toContainText("The page could not be opened");
  await expectAccessible(tab, "a page that failed to load");
  await menu("Customers").click();
  await expect(tab.getByRole("heading", { level: 1, name: "Customers" })).toBeVisible();
  await menu("Orders").click();
  await expect(failed).toBeVisible();

  await tab.unroute(files);
  await failed.getByRole("button", { name: "Load the page again" }).click();
  await expect(tab).toHaveURL("/orders");
  await expect(tab.getByRole("heading", { level: 1, name: "Orders" })).toBeVisible();
  await tab.close();
});

test("an editor beside the home page that fails to load keeps the page", async () => {
  const tab = await page.context().newPage();
  await useEnglish(tab);
  await tab.setViewportSize({ width: 1280, height: 900 });
  await tab.route("**/assets/Brand-*.js", (route) => route.abort());
  await tab.goto("/home-page");
  const sections = tab.getByRole("main").getByRole("heading", { name: "Sections" });
  await expect(sections).toBeVisible();
  await tab.frameLocator("iframe").getByRole("link", { name: "Lnen & Co." }).first().click();
  const beside = tab.locator("#home-beside");
  await expect(beside.getByRole("alert")).toContainText("The page could not be opened");
  await beside.getByRole("button", { name: "Back to the sections" }).click();
  await expect(sections).toBeVisible();
  await tab.close();
});
