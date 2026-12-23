import { expect, type Locator, type Page, test } from "@playwright/test";
import { adminApi, expectAccessible, newShop, run } from "./support.ts";

test.describe.configure({ mode: "serial" });

const name = `Tričko ${run}`;
let page: Page;
let productUrl = "";
let list = "";

const prices = () => page.getByRole("region", { name: "Price and stock" });
const price = (variant: string) => prices().getByLabel(`Price (CZK): ${variant}`, { exact: true });
const stock = (variant: string) => prices().getByLabel(`In stock: ${variant}`, { exact: true });
const unsaved = () => page.getByText(/^Unsaved changes/);
const update = () => page.getByRole("button", { name: "Update variants from options" });
const dialog = () => page.getByRole("dialog");

async function save(): Promise<void> {
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  await expect(unsaved()).toHaveCount(0);
}

async function addOption(index: number, option: string, values: string[]): Promise<Locator> {
  await page.getByRole("button", { name: "Add option" }).click();
  await page.getByLabel("Option name (en)").nth(index).fill(option);
  const group = page.getByRole("group", { name: option });
  for (const [i, value] of values.entries()) {
    if (i > 0) await group.getByRole("button", { name: "Add value" }).click();
    await group.getByLabel(`${option}: Values ${i + 1} (en)`).fill(value);
  }
  return group;
}

test.beforeAll(async ({ browser }) => {
  page = await newShop(browser, `editor-${run}`);
  const markets = await adminApi<{ items: { id: string }[] }>(page, "GET", "/markets");
  const created = await adminApi(page, "POST", "/price-lists", {
    code: "retail",
    name: "Retail",
    currency: "CZK",
    market_ids: markets.items.map((m) => m.id),
  });
  list = created.id;
});

test.afterAll(async () => {
  await page?.context().close();
});

test("a product without a price is not in the shop, and the page says what is missing", async () => {
  await page.goto("/products/new");
  await page.getByLabel("Name *").fill(name);
  await page.getByLabel("In stock").fill("12");
  await page.getByLabel("Status").selectOption({ label: "Active" });
  await page.getByRole("button", { name: "Create product" }).click();
  await expect(page).toHaveURL(/\/products\/[0-9a-f-]{36}$/);
  productUrl = new URL(page.url()).pathname;
  await expect(page.getByText("Add a price for Česko to show it.")).toBeVisible();
  const view = page.getByRole("link", { name: "View in shop" });
  await expect(view).toHaveCount(0);

  await price("Whole product").fill("499");
  await expect(unsaved()).toHaveText("Unsaved changes: 1 price");
  await save();
  await expect(page.getByText("Shoppers see it in the shop.")).toBeVisible();
  await expect(view).toBeVisible();
});

test("adding the first sizes keeps the price, the stock and its history", async () => {
  await addOption(0, "Size", ["S", "M"]);
  await expect(
    page.getByText("The price and 12 pieces in stock move to S. After saving you can change them"),
  ).toBeVisible();
  await page.getByLabel("Move them to").selectOption({ label: "M" });
  await expect(page.getByText("The price and 12 pieces in stock move to M.")).toBeVisible();
  await expectAccessible(page, "first option");
  await update().click();
  await expect(dialog()).toHaveCount(0);
  await expect(unsaved()).toHaveText("Unsaved changes: variants");
  await save();
  await page.reload();
  await expect(price("M")).toHaveValue("499.00");
  await expect(stock("M")).toHaveValue("12");
  await expect(price("S")).toHaveValue("");
  await expect(stock("S")).toHaveValue("0");

  await page.getByRole("link", { name: "Stock history and settings" }).click();
  await page.getByRole("button", { name: `Actions: ${name}, M` }).click();
  await page.getByRole("menuitem", { name: "Stock history" }).click();
  await expect(dialog().getByRole("row", { name: /Opening stock/ })).toContainText("+12");
  await page.keyboard.press("Escape");
});

test("a second option keeps every size, and a deleted one names its price and stock", async () => {
  await page.goto(productUrl);
  await price("S").fill("450");
  await save();
  await addOption(1, "Colour", ["Red", "Blue"]);
  await expect(page.getByText("S → S / Red, M → M / Red")).toBeVisible();
  await update().click();
  await save();
  await expect(price("S / Red")).toHaveValue("450.00");
  await expect(price("M / Red")).toHaveValue("499.00");
  await expect(stock("M / Red")).toHaveValue("12");
  await expect(price("M / Blue")).toHaveValue("");

  await page.getByText("Size · S, M").click();
  const size = page.getByRole("group", { name: "Size" });
  await size.getByRole("button", { name: "Remove option" }).click();
  await update().click();
  await expect(dialog()).toContainText("Delete 2 variants?");
  await expect(dialog()).toContainText("S / Red: CZK 450.00");
  await expect(dialog(), "the default variant stays").not.toContainText("M / Red");
  await dialog().getByRole("button", { name: "Cancel" }).click();
  await page.reload();

  await page.getByRole("button", { name: "Remove: M / Red" }).click();
  await expect(dialog()).toContainText("Delete 1 variant?");
  await expect(dialog()).toContainText("M / Red: CZK 499.00, 12 pieces");
  await expectAccessible(page, "deleting a variant");
  await dialog().getByRole("button", { name: "Cancel" }).click();
  await page.reload();
  await expect(price("M / Red")).toHaveValue("499.00");
  await expect(stock("M / Red")).toHaveValue("12");
});

test("the table shows today, a date in the details does not change it", async () => {
  const start = new Date(Date.now() + 86_400_000);
  await adminApi(page, "POST", "/sales", {
    name: "Tomorrow",
    discount: { type: "percent", basis_points: 1000 },
    targets: { all: true, product_ids: [], category_ids: [] },
    starts_at: start.toISOString(),
    ends_at: new Date(start.getTime() + 5 * 86_400_000).toISOString(),
  });
  await page.reload();
  await page.getByText("Compare-at prices and price history").click();
  const later = new Date(start.getTime() + 86_400_000);
  const local = new Date(later.getTime() - later.getTimezoneOffset() * 60_000);
  await page.getByLabel("As of").fill(local.toISOString().slice(0, 16));
  const details = prices().getByRole("region", { name: "Retail" });
  await expect(details.getByRole("row", { name: /^M \/ Red/ })).toContainText("CZK 449.10");
  await expect(prices().getByText(/On sale/)).toHaveCount(0);
  await page.getByText("Compare-at prices and price history").click();
  await expect(price("M / Red")).toHaveValue("499.00");
  await expect(prices().getByText(/On sale/)).toHaveCount(0);
});

test("a mistake in a folded price opens the details and stands on the field", async () => {
  await page.reload();
  await page.getByText("Compare-at prices and price history").click();
  const compareAt = prices().getByLabel("Compare-at (CZK): M / Red", { exact: true });
  await compareAt.fill("400");
  await page.getByText("Compare-at prices and price history").click();
  await expect(compareAt).toBeHidden();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(compareAt).toBeFocused();
  await expect(prices().getByText("The compare-at price must be higher than")).toBeVisible();
  await expectAccessible(page, "price mistake");
  await compareAt.fill("600");
  await save();
  await page.reload();
  await expect(price("M / Red")).toHaveValue("499.00");
  await page.getByText("Compare-at prices and price history").click();
  await expect(compareAt).toHaveValue("600.00");
});

test("a refused price leaves the product saved, and the next save sends only the price", async () => {
  const puts: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "PUT") puts.push(new URL(r.url()).pathname.replace(/[0-9a-f-]{36}/g, "*"));
  });
  let refuse = true;
  await page.route(`**/price-lists/${list}/prices`, (route) =>
    route.request().method() === "PUT" && refuse
      ? route.fulfill({
          status: 409,
          contentType: "application/problem+json",
          headers: { "access-control-allow-origin": "*" },
          json: { type: "about:blank", title: "Conflict", status: 409, code: "test_refusal" },
        })
      : route.fallback(),
  );
  await page.getByRole("textbox", { name: "Brand" }).fill("Lnen");
  await price("M / Red").fill("520");
  await price("M / Blue").fill("530");
  await expect(unsaved()).toHaveText("Unsaved changes: brand, 2 prices");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  const refused = prices().getByRole("alert");
  await expect(refused).toContainText("The product is saved, but these prices are not.");
  await expect(refused).toContainText("Price (CZK): M / Red, M / Blue");
  await expect(price("M / Red")).toHaveValue("520");
  await expect(unsaved()).toHaveText("Unsaved changes: 2 prices");
  expect(puts).toEqual(["/admin/v1/products/*", "/admin/v1/price-lists/*/prices"]);

  refuse = false;
  await save();
  expect(puts.slice(2)).toEqual(["/admin/v1/price-lists/*/prices"]);
  await expect(refused).toHaveCount(0);
  await page.reload();
  await expect(page.getByRole("textbox", { name: "Brand" })).toHaveValue("Lnen");
  await expect(price("M / Red")).toHaveValue("520.00");
  await expect(price("M / Blue")).toHaveValue("530.00");
  await page.unrouteAll();
});

test("the list shows variants, the lowest price and the stock behind a product", async () => {
  await page.goto("/products");
  const row = page.getByRole("row", { name: new RegExp(name) });
  await expect(row).toContainText("4 variants");
  await expect(row).toContainText("from CZK 450.00");
  await expect(row).toContainText("12 in 4 variants");
  await row.getByRole("link", { name: /^12 in 4 variants/ }).click();
  await expect(page.getByText(`Showing only ${name}.`)).toBeVisible();
  await expect(page.getByText("Low: 5 or fewer available, out of stock included.")).toBeVisible();
});

test("on a phone the page jumps to price and visibility", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(productUrl);
  await expect(price("M / Red")).toHaveValue("520.00");
  await expect(prices()).not.toBeInViewport();
  const jumps = page.getByRole("navigation", { name: "Parts of the product" });
  await jumps.getByRole("button", { name: "Price and stock" }).click();
  await expect(prices().getByRole("columnheader", { name: "In stock" })).toBeInViewport();
  await jumps.getByRole("button", { name: "Visibility" }).click();
  await expect(page.getByLabel("Status")).toBeInViewport();
  await page.setViewportSize({ width: 1280, height: 860 });
  await expect(jumps).toBeHidden();
});
