/**
 * WP5 acceptance: staff sign-in by magic link, catalog creation (category, product with
 * variants and an uploaded image), staff invitation, role-aware UI, axe on the main screens.
 */

import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { tabTo } from "../keyboard";
import { testContext } from "../rate-client";
import {
  createTenant,
  expectAccessible,
  magicLink,
  mainMenu,
  openPage,
  pngFixture,
  resetLink,
  run,
  screenshot,
  totp,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const owner = `owner-${run}@example.test`;
const clerk = `clerk-${run}@example.test`;
const shop = `E2E Shop ${run}`;
const productName = `Tričko E2E ${run}`;

let context: BrowserContext;
let page: Page;
let productUrl = "";

async function signInWithLink(p: Page, email: string): Promise<void> {
  await p.goto("/login");
  await expect(p.getByRole("heading", { name: "Sign in" })).toBeVisible();
  const since = new Date(Date.now() - 1000);
  await p.getByLabel("Email").fill(email);
  await p.getByRole("button", { name: "Email me a sign-in link" }).click();
  await expect(p.getByRole("status")).toContainText(email);
  await p.goto(await magicLink(email, since));
  await expect(p.getByRole("heading", { name: "Home" })).toBeVisible();
}

test.beforeAll(async ({ browser }) => {
  createTenant(`e2e-${run}`, shop, owner);
  context = await testContext(browser);
  page = await context.newPage();
  await useEnglish(page);
});

test.afterAll(async () => {
  await context.close();
});

async function expectWorkingAs(p: Page, role: string): Promise<void> {
  await expect(p.getByRole("link", { name: shop, exact: true }).first()).toBeVisible();
  await p.getByRole("button", { name: "Account menu", exact: true }).click();
  await expect(p.getByRole("menu").getByText(role, { exact: true })).toBeVisible();
  await p.keyboard.press("Escape");
}

test("owner signs in with a magic link from Mailpit", async () => {
  await page.goto("/login");
  await expectAccessible(page, "login");
  await screenshot(page, "01-login");
  await signInWithLink(page, owner);
  await openPage(page, "Analytics");
  await expectWorkingAs(page, "Owner");
  await expectAccessible(page, "dashboard");
  await screenshot(page, "02-dashboard");
});

test("creates a category", async () => {
  await openPage(page, "Products", "Categories");
  await expect(page.getByText("No categories yet")).toBeVisible();
  await page.getByRole("button", { name: "New category" }).first().click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name (cs)").fill("Trička");
  await dialog.getByLabel("Name (en)").fill("T-shirts");
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(dialog).toBeHidden();
  await page.getByRole("button", { name: "New category" }).first().click();
  await dialog.getByLabel("Parent category").selectOption({ label: "T-shirts" });
  await dialog.getByLabel("Name (en)").fill("Basic");
  await dialog.getByRole("button", { name: "Create" }).click();
  const tree = page.getByRole("list", { name: "Category tree" });
  await expect(tree.getByText("Basic")).toBeVisible();
  const menu = page.getByRole("button", { name: "Actions: Basic" });
  const choose = async (name: string) => {
    await menu.focus();
    await page.keyboard.press("Enter");
    const item = page.getByRole("menuitem", { name });
    await expect(async () => {
      await page.keyboard.press("ArrowDown");
      await expect(item).toBeFocused({ timeout: 200 });
    }).toPass();
    await page.keyboard.press("Enter");
  };
  await choose("Move to another category");
  await expect(dialog).toContainText("Move Basic");
  await dialog.getByLabel("Parent category").selectOption({ label: "Top level" });
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Category moved")).toBeVisible();
  await expect(menu).toBeFocused();
  await choose("Move up");
  await expect(tree.getByRole("listitem").first()).toContainText("Basic");
  await expect(menu).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("menuitem", { name: "Move up" })).toBeDisabled();
  await expect(page.getByRole("menuitem", { name: "Move down" })).toBeEnabled();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Change order" }).click();
  await page.getByRole("button", { name: "Move down: Basic" }).click();
  await expect(tree.getByRole("listitem").first()).toContainText("T-shirts");
  await expect(page.getByRole("button", { name: "Move up: Basic" })).toBeFocused();
  await page.getByRole("button", { name: "Done" }).click();
  await expect(page.getByRole("button", { name: "Move up: Basic" })).toHaveCount(0);
  await expectAccessible(page, "categories");
  await screenshot(page, "03-categories");
});

test("creates a product with variants and an uploaded image", async () => {
  await openPage(page, "Products");
  await expect(page.getByText("No products yet")).toBeVisible();
  await expectAccessible(page, "products-empty");
  await page.getByRole("link", { name: "New product" }).first().click();
  await expect(page.getByRole("heading", { name: "New product" })).toBeVisible();

  await page.getByLabel("Name *").fill(productName);
  await page.getByLabel("Category", { exact: true }).selectOption({ label: "T-shirts" });
  await page.getByRole("button", { name: "Create draft" }).click();
  await expect(page.getByText("Product created")).toBeVisible();
  await expect(page).toHaveURL(/\/products\/[0-9a-f-]{36}$/);
  productUrl = new URL(page.url()).pathname;
  await expect(page.getByRole("heading", { name: productName, level: 1 })).toBeVisible();
  await page.getByText("Search engines").click();
  await expect(page.getByLabel("Address in the shop")).toHaveValue(`tricko-e2e-${run}`);
  await page.getByRole("textbox", { name: "Brand" }).fill("Acme");

  // Options: Size S / M -> two variants.
  await page.getByRole("button", { name: "Add option" }).click();
  await page.getByLabel("Option name (cs)").fill("Velikost");
  await page.getByLabel("Option name (en)").fill("Size");
  const values = page.getByRole("group", { name: "Size" });
  await values.getByLabel("Size: Values 1 (en)").fill("S");
  await values.getByRole("button", { name: "Add value" }).click();
  await values.getByLabel("Size: Values 2 (en)").fill("M");
  await page.getByRole("button", { name: "Update variants" }).click();
  const variants = page.getByRole("table", { name: "Options and variants" });
  await expect(variants.getByRole("row")).toHaveCount(3);
  const skuS = variants.getByLabel("SKU: S");
  await expect(skuS, "the first size keeps the product's SKU").toHaveValue(/^TRICKO-E2E-/);
  const skuM = variants.getByLabel("SKU: M");
  await expect(skuM, "what an empty SKU becomes").toHaveAttribute("placeholder", /-M$/);
  await variants.getByLabel("EAN: S").fill("4006381333931");
  await variants.getByLabel("Weight (g): M").fill("180");

  const categories = page.getByRole("region", { name: "Categories and brand" });
  await expect(page.getByRole("checkbox", { name: "T-shirts" })).toBeChecked();
  await categories.getByText("Basic").click();
  await expect(page.getByRole("checkbox", { name: "Basic" })).toBeChecked();

  // Presigned upload -> worker -> ready.
  await page.locator("#media-upload").setInputFiles({
    name: "tricko.png",
    mimeType: "image/png",
    buffer: pngFixture(),
  });
  const image = page.getByRole("listitem", { name: "Image 1" });
  await expect(image.getByRole("img")).toBeVisible({ timeout: 30_000 });
  await image.getByText("Edit alt texts").click();
  await image.getByLabel("Alt text (en)").fill("Red T-shirt");

  await page.getByRole("button", { name: "Save product" }).click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  await expect(image.getByLabel("Alt text (en)")).toBeVisible();
  await expectAccessible(page, "product-editor");
  await screenshot(page, "04-product-editor");

  await page.getByRole("link", { name: "← Products" }).click();
  const row = page.getByRole("row", { name: new RegExp(productName) });
  await expect(row).toBeVisible();
  await expect(row).toContainText("2 variants");
  // Search by SKU substring (trigram-indexed on the server).
  await page.getByLabel("Search by name or SKU").fill(`-M`);
  await expect(page).toHaveURL(/q=-M/);
  await expect(row).toBeVisible();
  await page.getByLabel("Search by name or SKU").fill("does-not-exist-xyz");
  await expect(page.getByText("No products match these filters.")).toBeVisible();
  await page.getByRole("button", { name: "Clear filters" }).click();
  await expect(row).toBeVisible();
  await expectAccessible(page, "products");
  await screenshot(page, "05-products");

  // Tablet width: the layout keeps the navigation and the table usable.
  await page.setViewportSize({ width: 768, height: 1024 });
  await expect(mainMenu(page).getByRole("link", { name: "Products", exact: true })).toBeVisible();
  await expect(row).toBeVisible();
  await screenshot(page, "05b-products-tablet");
  await page.setViewportSize({ width: 1280, height: 860 });
});

test("keyboard only: edits and saves a product", async () => {
  await page.goto(productUrl);
  const brand = page.getByRole("textbox", { name: "Brand" });
  await tabTo(page, brand);
  await page.keyboard.press("ControlOrMeta+A");
  await page.keyboard.type("Acme Keyboard");
  const save = page.getByRole("button", { name: "Save product" });
  await tabTo(page, save);
  const saved = page.waitForResponse(
    (response) =>
      response.url().includes("/admin/v1/products/") && response.request().method() === "PUT",
  );
  await page.keyboard.press("Enter");
  expect((await saved).status()).toBe(200);
  await page.reload();
  await expect(brand).toHaveValue("Acme Keyboard");
});

test("sets up tax, a price list, variant prices, a sale, a coupon and stock", async () => {
  // Tax settings (owner/admin, fresh sign-in).
  await openPage(page, "Settings", "Payments and tax", "Tax");
  await expect(page.getByText("Tax settings are not configured yet")).toBeVisible();
  await page.getByLabel("VAT ID (DIČ)").fill("CZ12345678");
  await expectAccessible(page, "tax-settings");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Changes saved")).toBeVisible();
  await expect(page.getByText("Tax settings are not configured yet")).toBeHidden();
  await screenshot(page, "10-tax-settings");

  // A CZK price list for the Czech market.
  await openPage(page, "Discounts", "Price lists");
  await expect(page.getByText("No price lists yet")).toBeVisible();
  await page.getByRole("button", { name: "New price list" }).first().click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill("Retail CZ");
  await dialog.getByText("Česko", { exact: true }).click();
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("heading", { name: "Retail CZ", level: 1 })).toBeVisible();
  await page.getByRole("link", { name: "← Price lists" }).click();
  await expect(page.getByRole("row", { name: /Retail CZ/ })).toContainText("Česko");
  await expectAccessible(page, "price-lists");
  await screenshot(page, "11-price-lists");

  // Per-variant prices in the product editor.
  await page.goto(productUrl);
  const prices = page.getByRole("region", { name: "Price and stock" });
  await prices.getByLabel("Regular price (CZK): S", { exact: true }).fill("499");
  await prices.getByLabel("Regular price (CZK): M", { exact: true }).fill("549,90");
  await expect(page.getByText("Unsaved changes: 2 prices")).toBeVisible();
  await page.getByRole("button", { name: "Save product" }).click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  await prices.getByText("Compare-at prices and price history").click();
  const details = prices.getByRole("region", { name: "Retail CZ" });
  await expect(details.getByRole("row", { name: /^S/ })).toContainText("499.00");

  // A running 10 % sale shows up in the prices and the Omnibus figures.
  await openPage(page, "Discounts", "Sale prices");
  await page.getByRole("button", { name: "New sale" }).first().click();
  await dialog.getByLabel("Name").fill("Autumn");
  await dialog.getByLabel("Discount (%)").fill("10");
  await dialog.getByRole("button", { name: "Create" }).click();
  const sale = page.getByRole("row", { name: /Autumn/ });
  await expect(sale).toContainText("Active");
  await expectAccessible(page, "sales");
  await screenshot(page, "12-sales");
  await page.goto(productUrl);
  await expect(prices.getByRole("row", { name: /^S/ })).toContainText("On sale");
  await expect(prices.getByRole("row", { name: /^S/ })).toContainText("Price now CZK 449.10");
  await expect(prices.getByRole("row", { name: /^S/ })).toContainText(
    "−10 % from the lowest price of the 30 days before the reduction, CZK 499.00",
  );
  await prices.getByText("Compare-at prices and price history").click();
  await prices.getByText("Price history: S").click();
  await expect(prices.getByRole("cell", { name: "Sale", exact: true }).first()).toBeVisible();
  await expectAccessible(page, "product-prices");
  await prices.scrollIntoViewIfNeeded();
  await screenshot(page, "13-product-prices");

  // A coupon.
  await openPage(page, "Discounts", "Coupons");
  await page.getByRole("button", { name: "New coupon" }).first().click();
  await dialog.getByRole("textbox", { name: "Code", exact: true }).fill("welcome10");
  await dialog.getByLabel("Discount (%)").fill("10");
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("row", { name: /WELCOME10/ })).toContainText("Not used yet");
  await expectAccessible(page, "coupons");
  await screenshot(page, "14-coupons");

  // Stock: adjust with a reason, then read it in the movement log.
  await page.goto(productUrl);
  await page.getByRole("link", { name: "Stock history and settings" }).click();
  await expect(page.getByText(`Showing only ${productName}.`)).toBeVisible();
  const stock = page.getByLabel(/^In stock: .*, S$/);
  await stock.fill("+10");
  await page.getByLabel("Reason", { exact: true }).selectOption({ label: "Other" });
  await page.getByLabel("Your reason").fill("Initial stock");
  await page.getByRole("button", { name: "Save stock" }).click();
  await expect(page.getByText("Stock updated")).toBeVisible();
  await expect(stock).toHaveValue("10");
  await expectAccessible(page, "inventory");
  await screenshot(page, "15-inventory");
  await page.getByRole("button", { name: /^Actions: .*, S$/ }).click();
  await page.getByRole("menuitem", { name: "Stock history" }).click();
  await expect(dialog.getByRole("row", { name: /Adjusted/ })).toContainText("Initial stock");
  await expect(dialog.getByRole("row", { name: /Adjusted/ })).toContainText("+10");
  await expectAccessible(page, "movements");
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
});

test("saving the product keeps typed prices, and a new variant can be priced", async () => {
  await page.goto(productUrl);
  const prices = page.getByRole("region", { name: "Price and stock" });
  const small = prices.getByLabel("Regular price (CZK): S", { exact: true });
  await small.fill("510");
  await page.getByText("Size · S, M").click();
  const values = page.getByRole("group", { name: "Size" });
  await values.getByRole("button", { name: "Add value" }).click();
  await expect(page.getByText("The variants below do not match the options yet.")).toBeVisible();
  await values.getByLabel("Size: Values 3 (en)").fill("L");
  await page.getByRole("button", { name: "Update variants" }).click();
  await page.getByRole("button", { name: "Save product" }).click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  const large = prices.getByLabel("Regular price (CZK): L", { exact: true });
  await expect(large).toBeVisible();
  await expect(small).toHaveValue("510.00");

  const save = page.getByRole("button", { name: "Save product" });
  const unsaved = page.getByText(/^Unsaved changes/);
  await large.fill("610");
  await expect(unsaved).toHaveText("Unsaved changes: 1 price");
  await save.click();
  await expect(unsaved).toHaveCount(0);
  await page.reload();
  await expect(small).toHaveValue("510.00");
  await expect(large).toHaveValue("610.00");
  await small.fill("510");
  await expect(unsaved, "the same amount is not a change").toHaveCount(0);
});

test("invites a staff member by email", async () => {
  await openPage(page, "Settings", "Team and security", "Staff");
  await expect(page.getByRole("cell", { name: `${owner} (you)`, exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Invite member" }).click();
  const dialog = page.getByRole("dialog");
  const since = new Date(Date.now() - 1000);
  await dialog.getByLabel("Email").fill(clerk);
  await dialog.getByLabel("Role").selectOption("staff");
  await dialog.getByRole("button", { name: "Invite member" }).click();
  await expect(page.getByText(`Invitation sent to ${clerk}`)).toBeVisible();
  await expect(page.getByRole("cell", { name: clerk, exact: true })).toBeVisible();
  // The invitation is a sign-in link in Mailpit.
  expect(await magicLink(clerk, since)).toContain("/api/auth/magic-link/verify");
  await expectAccessible(page, "staff");
  await screenshot(page, "06-staff");

  await openPage(page, "Settings", "Team and security", "Activity log");
  const log = page.getByRole("table", { name: "Activity log" });
  await expect(log.getByRole("row", { name: `Invited team member ${clerk}` })).toContainText("You");
  await page.getByRole("button", { name: "Add filter" }).click();
  const panel = page.getByRole("dialog", { name: "Filter the list" });
  await panel.getByRole("tab", { name: "Area" }).click();
  await panel.getByText("Products", { exact: true }).click();
  await panel.getByRole("button", { name: "Done" }).click();
  await expect(log.getByRole("row", { name: "Invited team member" })).toHaveCount(0);
  await log
    .getByRole("row", { name: `Created product ${productName}` })
    .getByRole("button", { name: /^Details/ })
    .click();
  const details = page.getByRole("dialog", { name: "Details" });
  await details.getByText("Technical data").click();
  await expect(details.getByText("product.created", { exact: true })).toBeVisible();
  await expectAccessible(page, "audit-log-details");
  await details.getByRole("button", { name: "Close" }).click();
  await log.getByRole("link", { name: productName }).first().click();
  await expect(page).toHaveURL(/\/products\/[0-9a-f-]{36}$/);
  await page.goBack();
  await expectAccessible(page, "audit-log");
  await screenshot(page, "07-audit-log");
});

test("a staff member sees only what their role allows", async ({ browser }) => {
  const ctx = await testContext(browser);
  const p = await ctx.newPage();
  await useEnglish(p);
  await signInWithLink(p, clerk);
  await openPage(p, "Analytics");
  await expectWorkingAs(p, "Staff");
  await openPage(p, "Settings");
  const menu = mainMenu(p);
  await expect(menu.getByRole("link", { name: "Shop", exact: true })).toBeVisible();
  await expect(p.getByRole("link", { name: "Email branding", exact: true })).toBeVisible();
  for (const hidden of ["Team and security", "Import", "Staff", "Activity log", "Email history"])
    await expect(p.getByRole("link", { name: hidden, exact: true })).toHaveCount(0);
  await expect(p.getByRole("heading", { name: "Team and security" })).toHaveCount(0);
  await expectAccessible(p, "settings as staff");

  await p.goto("/staff");
  await expect(p.getByText("You don't have access")).toBeVisible();
  await p.goto("/markets");
  await expect(p.getByRole("button", { name: "New market" })).toBeDisabled();
  await expect(p.getByText("Only owners and admins can create and change markets.")).toBeVisible();
  await screenshot(p, "08-staff-role-markets");
  await p.goto("/settings/tax");
  await expect(p.getByText("Only owners and admins can change tax settings.")).toBeVisible();
  await expect(p.getByRole("button", { name: "Save", exact: true })).toBeDisabled();
  await p.goto("/price-lists");
  await expect(p.getByRole("link", { name: "Retail CZ" })).toBeVisible();
  await expect(p.getByRole("button", { name: "New price list" })).toHaveCount(0);

  // Catalog work is allowed: the product created by the owner is visible.
  await p.goto("/products");
  await expect(p.getByRole("link", { name: productName, exact: true })).toBeVisible();
  await ctx.close();
});

test("owner sets a password, turns on TOTP and signs in with password + code", async ({
  browser,
}) => {
  const password = `Correct horse ${run} battery`;
  await page.goto("/account/security");
  await expect(page.getByRole("heading", { name: "Account security" })).toBeVisible();
  await expect(page.getByText("Step 1 of 2: set a password")).toBeVisible();
  // Invited by magic link: no password yet, which two-factor needs.
  const since = new Date(Date.now() - 1000);
  await page.getByRole("button", { name: "Email me a link to set a password" }).click();
  await expect(page.getByText("Check your email for the link to set a password.")).toBeVisible();
  await page.goto(await resetLink(owner, since));
  await expect(page.getByRole("heading", { name: "Set a new password" })).toBeVisible();
  await page.getByLabel("New password").fill(password);
  await page.getByRole("button", { name: "Save password" }).click();
  await expect(page.getByText("Password saved.")).toBeVisible();

  // The reset revoked the sessions: sign in with the new password.
  await page.getByRole("link", { name: "Sign in and continue" }).click();
  await page.getByLabel("Email").fill(owner);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page).toHaveURL("/account/security");
  await page.getByLabel("Current password").fill(password);
  await page.getByRole("button", { name: "Turn on two-factor" }).click();
  await expect(page.getByRole("img", { name: "QR code for your authenticator app" })).toBeVisible();
  const secret = await page.getByLabel("Secret key").inputValue();
  await expectAccessible(page, "security-enrollment");
  await screenshot(page, "09-security-2fa");
  await page.getByLabel("Code from the app").fill(await totp(secret));
  await page.getByRole("button", { name: "Activate" }).click();
  await expect(page.getByText("Two-factor authentication is on.")).toBeVisible();
  await expect(page.getByText("On", { exact: true })).toBeVisible();

  // A fresh browser: password, then the TOTP challenge; magic links are refused for 2FA users.
  const ctx = await testContext(browser);
  const p = await ctx.newPage();
  await useEnglish(p);
  await p.goto("/login");
  await p.getByLabel("Email").fill(owner);
  await p.getByLabel("Password").fill(password);
  await p.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(p.getByRole("heading", { name: "Two-factor authentication" })).toBeVisible();
  await expectAccessible(p, "two-factor");
  await p.getByLabel("Authentication code").fill("000000");
  await p.getByRole("button", { name: "Verify" }).click();
  await expect(p.getByRole("alert")).toContainText("The code is not valid");
  await p.getByLabel("Authentication code").fill(await totp(secret));
  await p.getByRole("button", { name: "Verify" }).click();
  await expect(p.getByRole("heading", { name: "Home" })).toBeVisible();
  await ctx.close();
});
