import { readFileSync } from "node:fs";
import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, mainMenu, signInOwner, tooWide } from "./support.ts";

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
  await expect(link("All orders")).toHaveAttribute("aria-current", "page");
  await expect(openSections()).toHaveText(["Orders"]);

  await link("Discounts").click();
  await expect(page).toHaveURL("/sales");
  await expect(openSections()).toHaveText(["Discounts"]);
  await expect(link("All orders")).toHaveCount(0);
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
  await expect(main.getByRole("link")).toHaveCount(19);
  await expect(main.getByRole("link", { name: "Account security" })).toHaveAttribute(
    "href",
    "/account/security",
  );
  await expectAccessible(page, "settings overview");
  await main.getByRole("link", { name: "Markets", exact: true }).click();
  await expect(page).toHaveURL("/markets");
  await expect(openSections()).toHaveText(["Shop"]);
});

test("the phone drawer has the same menus", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/");
  const menuButton = page.getByRole("button", { name: "Menu", exact: true });
  const drawer = page.getByRole("dialog");
  await menuButton.click();
  await link("Products").click();
  await expect(page).toHaveURL("/products");
  await expect(openSections()).toHaveText(["Products"]);
  await expectAccessible(page, "phone menu");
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

/** Pages of parts that are not merged yet, with the reason. The last merge empties this list. */
const catalogue = "part 2, catalogue (SHOP-164)";
const storeAndAnalytics = "part 4, online store and analytics (SHOP-166)";
const NOT_YET: Record<string, string> = {
  "/products": catalogue,
  "/categories": catalogue,
  "/collections": catalogue,
  "/inventory": catalogue,
  "/parameters": catalogue,
  "/themes": storeAndAnalytics,
  "/content/pages": storeAndAnalytics,
  "/content/blog": storeAndAnalytics,
  "/content/menus": storeAndAnalytics,
  "/content/redirects": storeAndAnalytics,
  "/settings/search": storeAndAnalytics,
  "/settings/recommendations": storeAndAnalytics,
  "/analytics": storeAndAnalytics,
  "/insights": storeAndAnalytics,
  "/experiments": storeAndAnalytics,
};

test("on a phone no page and no table of the navigation is wider than its frame", async () => {
  test.setTimeout(120_000);
  const nav = readFileSync(new URL("../../apps/admin/src/lib/nav.ts", import.meta.url), "utf8");
  const paths = [...nav.matchAll(/href: "(\/[^"]*)"/g)]
    .map(([, path]) => path ?? "")
    .filter((path) => !(path in NOT_YET));
  expect(paths).toContain("/settings/emails");
  const wide: Record<string, string[]> = {};
  const visit = async () => {
    const phone = await page.context().newPage();
    await phone.setViewportSize({ width: 390, height: 844 });
    for (let path = paths.pop(); path; path = paths.pop()) {
      await phone.goto(path);
      const main = phone.getByRole("main");
      await expect(main.getByRole("heading", { level: 1 }), path).toBeVisible();
      await phone.waitForLoadState("networkidle");
      await expect(main.getByText("Loading…"), path).toHaveCount(0);
      const width = await phone.evaluate(() => document.documentElement.scrollWidth);
      const found = await tooWide(phone);
      if (width > 390) found.push(`the page itself: ${width} px`);
      if (found.length > 0) wide[path] = found;
    }
    await phone.close();
  };
  await Promise.all([visit(), visit(), visit(), visit()]);
  expect(wide).toEqual({});
});
