import { expect, type Locator, type Page, test } from "@playwright/test";
import {
  adminApi,
  expectAccessible,
  hold,
  newShop,
  pngFixture,
  run,
  sql,
  typeAt,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const name = `Tričko ${run}`;
let page: Page;
let productUrl = "";
let list = "";

const prices = () => page.getByRole("region", { name: "Price and stock" });
const price = (variant: string) =>
  prices().getByLabel(`Regular price (CZK): ${variant}`, { exact: true });
const stock = (variant: string) => prices().getByLabel(`In stock: ${variant}`, { exact: true });
const unsaved = () => page.getByText(/^Unsaved changes/);
const update = () => page.getByRole("button", { name: /^Update variants/ });
const dialog = () => page.getByRole("dialog");

async function save(): Promise<void> {
  await page.getByRole("button", { name: "Save product" }).click();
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
  const notice = page.getByRole("status").filter({ hasText: "12 pieces in stock move to M." });
  await expect(notice.getByRole("button", { name: "Update variants" })).toBeVisible();
  await expectAccessible(page, "first option");
  await update().click();
  await expect(dialog()).toHaveCount(0);
  await expect(unsaved()).toHaveText("Unsaved changes: variants");
  await expect(prices()).toContainText(
    "Save to create the variants, then enter their prices and quantities.",
  );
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
  await page.getByRole("button", { name: "Save product" }).click();
  await expect(compareAt).toBeFocused();
  await expect(compareAt).toHaveAccessibleDescription(
    "The compare-at price must be higher than the price.",
  );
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
  await page.getByRole("button", { name: "Save product" }).click();
  const refused = prices().getByRole("alert");
  await expect(refused).toContainText("The product is saved, but these prices are not.");
  await expect(refused).toContainText("Regular price (CZK): M / Red, M / Blue");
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
  await page.getByRole("button", { name: "Add filter" }).click();
  await expect(
    page.getByRole("checkbox", {
      name: "Running low: 5 or fewer available, out of stock included",
    }),
  ).toBeAttached();
});

test("on a phone the page jumps to price and visibility", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(productUrl);
  await expect(price("M / Red")).toHaveValue("520.00");
  await expect(prices()).not.toBeInViewport();
  const jumps = page.getByRole("navigation", { name: "Parts of the product" });
  for (const part of ["Price and stock", "Options and variants", "Visibility"])
    await expect(jumps.getByRole("button", { name: part })).toBeVisible();
  await jumps.getByRole("button", { name: "Price and stock" }).click();
  const priced = prices().getByRole("button", { name: /^M \/ Red/ });
  await expect(prices().getByRole("button").first()).toBeInViewport();
  await expect(priced).toContainText("CZK 520.00");
  await expect(priced).toContainText(/In stock: \d+, \d+ available/);
  await expect(price("M / Red")).toBeHidden();
  const spills = await prices()
    .getByRole("row")
    .evaluateAll((rows) => rows.filter((r) => r.scrollHeight > r.clientHeight + 1).length);
  expect(spills, "a closed row holds all of its text").toBe(0);
  await priced.click();
  await price("M / Red").fill("521");
  await priced.click();
  await expect(price("M / Red"), "a typed price is never folded away").toBeVisible();
  await price("M / Red").fill("520.00");
  await expect(price("M / Red")).toBeVisible();
  await priced.click();
  await expect(price("M / Red")).toBeHidden();
  await expectAccessible(page, "prices on a phone");
  await expect(page.getByRole("table", { name: "Options and variants" })).toBeHidden();
  await expect(prices().getByRole("button", { name: /^M \/ Red/ })).toHaveCount(1);
  await expect(prices().getByRole("textbox", { name: "SKU: M / Red" })).toHaveCount(0);
  await priced.click();
  const row = prices().getByRole("row", { name: /^M \/ Red/ });
  for (const field of ["SKU: M / Red", "EAN: M / Red", "Weight (g): M / Red"])
    await expect(row.getByRole("textbox", { name: field })).toBeVisible();
  await expect(row.getByRole("radio", { name: "Default: M / Red" })).toBeVisible();
  await stock("M / Red").fill("+1");
  await expect(row.getByRole("button", { name: /^Save stock/ })).toBeVisible();
  await row.getByRole("button", { name: "Cancel" }).click();
  await row.getByRole("textbox", { name: "EAN: M / Red" }).fill("12");
  await priced.click();
  await expect(row.getByText("Invalid EAN"), "a mistake keeps the row open").toBeVisible();
  await row.getByRole("textbox", { name: "EAN: M / Red" }).fill("");
  await expect(unsaved()).toHaveCount(0);
  await expectAccessible(page, "a variant on a phone");
  await jumps.getByRole("button", { name: "Visibility" }).click();
  await expect(page.getByLabel("Status")).toBeInViewport();
  await page.setViewportSize({ width: 1280, height: 860 });
  await expect(jumps.getByRole("button", { name: "Visibility" })).toBeHidden();
  await jumps.getByRole("button", { name: "Options and variants" }).click();
  await expect(page.getByRole("table", { name: "Options and variants" })).toBeInViewport();
});

interface Stored {
  id: string;
  options: { values: { code: string }[] }[];
  variants: { id: string; sku: string }[];
  parameters: { parameter_id: string; variant_sku?: string | null }[];
}
const stored = (id: string) => adminApi<Stored>(page, "GET", `/products/${id}`);
const movements = async (variant: string) =>
  (await adminApi<{ items: unknown[] }>(page, "GET", `/inventory/${variant}/movements`)).items;
const sizeEditor = async (summary: string) => {
  await page.getByText(summary).click();
  return page.getByRole("group", { name: "Size" });
};

/** S for CZK 500.00 with 4 pieces and M for 600.00 with 7; a care for both, a fit for each of `own`. */
async function twoSizes(title: string, own = ["s", "m"]): Promise<Stored> {
  const key = title.toLowerCase();
  const parameter = async (part: string) => {
    const body = { key: `${key}-${part}`, kind: "text", name_i18n: { en: `${title} ${part}` } };
    return (await adminApi(page, "POST", "/parameters", body)).id;
  };
  const [care, fit] = [await parameter("care"), await parameter("fit")];
  const sizes = ["s", "m"].map((code) => ({ code, sku: `${key}-${code}-${run}`.toUpperCase() }));
  const product = await adminApi<Stored>(page, "POST", "/products", {
    status: "active",
    translations: [{ locale: "cs", name: title, slug: `${key}-${run}` }],
    options: [
      {
        code: "size",
        name_i18n: { en: "Size" },
        values: sizes.map(({ code }) => ({ code, name_i18n: { en: code.toUpperCase() } })),
      },
    ],
    variants: sizes.map(({ code, sku }) => ({ sku, option_values: { size: code } })),
    parameters: [
      { parameter_id: care, value: { en: "Wash cold" } },
      ...sizes
        .filter(({ code }) => own.includes(code))
        .map(({ sku }) => ({ parameter_id: fit, value: { en: "Slim" }, variant_sku: sku })),
    ],
  });
  const [s, m] = product.variants.map((v) => v.id);
  await adminApi(page, "PUT", `/price-lists/${list}/prices`, {
    items: [
      { variant_id: s, amount_minor: 50_000 },
      { variant_id: m, amount_minor: 60_000 },
    ],
  });
  await adminApi(page, "POST", `/inventory/${s}/adjustments`, { on_hand: 4 });
  await adminApi(page, "POST", `/inventory/${m}/adjustments`, { on_hand: 7 });
  await page.goto(`/products/${product.id}`);
  await expect(price("M")).toHaveValue("600.00");
  await expect(stock("M")).toHaveValue("7");
  return product;
}

test("a size that is removed and typed again is new, and what goes with the old one is named", async () => {
  const before = await twoSizes("Mikina");
  await price("M").fill("777");
  const size = await sizeEditor("Size · S, M");
  await size.getByRole("button", { name: "Remove: M" }).click();
  await size.getByRole("button", { name: "Add value" }).click();
  await size.getByLabel("Size: Values 2 (en)").fill("M");
  await update().click();
  await expect(dialog()).toContainText("Delete 1 variant?");
  await expect(dialog()).toContainText("M: CZK 600.00, 7 pieces");
  await expect(dialog()).toContainText("Typed and not saved: 777 CZK");
  await expect(dialog()).toContainText("Its own parameters: Mikina fit");
  await expectAccessible(page, "what goes with a variant");
  await dialog().getByRole("button", { name: "Delete variant" }).click();

  const row = prices().getByRole("row", { name: /^M\b/ });
  await expect(row).toContainText("Deleted when you save");
  await expect(price("M")).toBeDisabled();
  await expect(price("M")).toHaveValue("600.00");
  await expect(stock("M")).toHaveCount(0);
  await expect(unsaved()).toHaveText("Unsaved changes: variants, parameters");
  await save();
  await page.reload();
  await expect(price("S")).toHaveValue("500.00");
  await expect(stock("S")).toHaveValue("4");
  await expect(price("M")).toHaveValue("");
  await expect(stock("M")).toHaveValue("0");

  const after = await stored(before.id);
  expect(after.variants[0]?.id).toBe(before.variants[0]?.id);
  expect(after.variants[1]?.id).not.toBe(before.variants[1]?.id);
  expect(after.options[0]?.values.map((v) => v.code)).toEqual(["s", "m-2"]);
  expect(after.parameters.map((p) => p.variant_sku ?? null)).toEqual([
    null,
    before.variants[0]?.sku,
  ]);
  expect(await movements(after.variants[0]?.id ?? "")).toHaveLength(1);
  expect(await movements(after.variants[1]?.id ?? "")).toHaveLength(0);
});

test("deleting a variant with an empty SKU leaves the parameters of the product alone", async () => {
  const before = await twoSizes("Cepice", ["s"]);
  const variants = page.getByRole("table", { name: "Options and variants" });
  await variants.getByLabel("SKU: M").fill("");
  await variants.getByRole("button", { name: "Remove: M" }).click();
  await dialog().getByRole("button", { name: "Delete variant" }).click();
  await save();
  await page.reload();
  await expect(price("S")).toHaveValue("500.00");
  await expect(stock("S")).toHaveValue("4");
  await expect(price("M")).toHaveCount(0);
  const after = await stored(before.id);
  expect(after.variants).toEqual([before.variants[0]]);
  expect(after.parameters).toHaveLength(2);
  expect(after.parameters).toEqual(before.parameters);
  expect(await movements(after.variants[0]?.id ?? "")).toHaveLength(1);
});

test("the deletion dialog names every typed amount and waits for the parameter names", async () => {
  const { variants } = await twoSizes("Sukne");
  await adminApi(page, "PUT", `/price-lists/${list}/prices`, {
    items: [{ variant_id: variants[1]?.id, amount_minor: 60_000, compare_at_minor: 90_000 }],
  });
  await page.reload();
  await page.getByText("Compare-at prices and price history").click();
  const compareAt = prices().getByLabel("Compare-at (CZK): M", { exact: true });
  const table = page.getByRole("table", { name: "Options and variants" });
  const removeM = table.getByRole("button", { name: "Remove: M" });
  await price("M").fill("777");
  await compareAt.fill("12x");
  await removeM.click();
  await expect(dialog()).toContainText("Typed and not saved: 777 CZK, compare-at 12x CZK");
  await dialog().getByRole("button", { name: "Cancel" }).click();
  await compareAt.fill("");
  await removeM.click();
  await expect(dialog()).toContainText("Typed and not saved: 777 CZK, compare-at cleared (CZK)");
  await dialog().getByRole("button", { name: "Cancel" }).click();

  const parameters = await hold(page, "**/admin/v1/parameters*", "GET");
  await page.reload();
  await removeM.click();
  const confirm = dialog().getByRole("button", { name: "Delete variant" });
  await parameters.asked();
  await expect(confirm).toBeDisabled();
  parameters.answer({ refuse: true });
  await dialog().getByRole("button", { name: "Try again" }).click();
  await expect(confirm).toBeDisabled();
  await parameters.asked();
  parameters.answer();
  await expect(dialog()).toContainText("Its own parameters: Sukne fit");
  await expect(confirm).toBeEnabled();
  await page.unrouteAll();
});

test("a price typed before the first size is named on the row that gets it", async () => {
  const product = await adminApi<Stored>(page, "POST", "/products", {
    status: "draft",
    translations: [{ locale: "cs", name: "Hrnek", slug: `hrnek-${run}` }],
    variants: [{ sku: `HRNEK-${run}` }],
  });
  await adminApi(page, "PUT", `/price-lists/${list}/prices`, {
    items: [{ variant_id: product.variants[0]?.id, amount_minor: 29_900 }],
  });
  await page.goto(`/products/${product.id}`);
  await price("Whole product").fill("320");
  const group = await addOption(0, "Size", ["S"]);
  await update().click();
  const row = (size: string) =>
    page
      .getByRole("table", { name: "Options and variants" })
      .getByRole("row", { name: new RegExp(`^${size}\\b`) });
  await expect(row("S"), "a single first size").toContainText("After saving 320 CZK");
  await group.getByRole("button", { name: "Add value" }).click();
  await group.getByLabel("Size: Values 2 (en)").fill("M");
  await update().click();
  await expect(row("S")).toContainText("CZK 299.00");
  await expect(row("S")).toContainText("After saving 320 CZK");
  await expect(row("M")).not.toContainText("After saving");
});

test("removing the last option asks which variant stays", async () => {
  const before = await twoSizes("Sala");
  const size = await sizeEditor("Size · S, M");
  await size.getByRole("button", { name: "Remove option" }).click();
  const stays = page.getByLabel("Variant that stays");
  await expect(stays.locator("option:checked"), "the default variant").toHaveText("S");
  await stays.selectOption({ label: "M" });
  await expectAccessible(page, "which variant stays");
  await update().click();
  await expect(dialog()).toContainText("S: CZK 500.00, 4 pieces");
  await dialog().getByRole("button", { name: "Delete variant" }).click();
  await save();
  await page.reload();
  await expect(price("Whole product")).toHaveValue("600.00");
  await expect(stock("Whole product")).toHaveValue("7");
  expect((await stored(before.id)).variants.map((v) => v.id)).toEqual([before.variants[1]?.id]);
});

test("the form is locked while a save runs and keeps what was typed, refused or accepted", async () => {
  await twoSizes("Ponozky");
  const brand = page.getByLabel("Brand", { exact: true });
  const saveButton = page.getByRole("button", { name: "Save product" });
  const saving = page.getByRole("button", { name: "Saving…" });
  const putPrices = await hold(page, `**/price-lists/${list}/prices`, "PUT");

  await brand.fill("Lnen");
  await price("S").fill("510");
  await saveButton.click();
  await putPrices.asked();
  await typeAt(page, brand, "XYZ");
  await expect(brand).toHaveValue("Lnen");
  await expect(saving).toBeDisabled();
  putPrices.answer({ refuse: true });
  await expect(prices().getByRole("alert")).toContainText("these prices are not");
  await expect(brand).toHaveValue("Lnen");
  await expect(price("S")).toHaveValue("510");
  await expect(price("S")).toBeFocused();
  await expect(unsaved()).toHaveText("Unsaved changes: 1 price");

  await brand.fill("Lnen Praha");
  await brand.press("Enter");
  await putPrices.asked();
  await typeAt(page, brand, "XYZ");
  putPrices.answer();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  await expect(brand, "the save began in this field").toBeFocused();
  await expect(brand).toHaveValue("Lnen Praha");
  await expect(unsaved()).toHaveCount(0);

  await price("M").fill("610");
  await saveButton.click();
  await putPrices.asked();
  putPrices.answer();
  await expect(saveButton).toBeFocused();
  await page.unrouteAll();
  await page.reload();
  await expect(brand).toHaveValue("Lnen Praha");
  await expect(price("S")).toHaveValue("510.00");
  await expect(price("M")).toHaveValue("610.00");
});

test("a picture that is still uploading is waited for, and saved", async () => {
  const { id } = await twoSizes("Batoh");
  const upload = await hold(page, "**/admin/v1/assets/uploads", "POST");
  const saves: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "PUT" && r.url().endsWith(`/products/${id}`)) saves.push(r.url());
  });
  const saveButton = page.getByRole("button", { name: "Save product" });
  await page.getByLabel("Brand", { exact: true }).fill("Lnen");
  await page.locator("#media-upload").setInputFiles({
    name: "bag.png",
    mimeType: "image/png",
    buffer: pngFixture(),
  });
  await upload.asked();
  await expect(saveButton).toBeDisabled();
  await expect(page.getByText("You can save when the pictures are uploaded.")).toBeVisible();
  await page.getByLabel("Brand", { exact: true }).press("Enter");
  expect(saves).toEqual([]);
  upload.answer();
  await expect(page.getByRole("listitem", { name: "Image 1" })).toBeVisible();
  await expect(saveButton).toBeEnabled();
  await page.unrouteAll();
  await save();
  await page.reload();
  await expect(page.getByRole("listitem", { name: "Image 1" })).toBeVisible();
});

test("a category a bulk change adds during a save stays after the next save", async () => {
  const category = async (name: string) => {
    const translations = [{ locale: "en", name, slug: `${name.toLowerCase()}-${run}` }];
    return (await adminApi(page, "POST", "/categories", { parent_id: null, translations })).id;
  };
  const [, bulk] = [await category("Warm"), await category("Bulk"), await category("Knitted")];
  const { id } = await twoSizes("Svetr");
  const box = (name: string) => page.getByRole("checkbox", { name, exact: true });
  const get = await hold(page, `**/admin/v1/products/${id}`, "GET");

  await box("Warm").press("Space");
  await page.getByRole("button", { name: "Save product" }).click();
  await get.asked();
  sql(`INSERT INTO product_categories (tenant_id, product_id, category_id)
       SELECT tenant_id, id, '${bulk}' FROM products WHERE id = '${id}'`);
  await typeAt(page, page.locator("label").filter({ hasText: /^Knitted$/ }), "");
  get.answer();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  await page.unrouteAll();
  if (!(await box("Knitted").isChecked())) await box("Knitted").press("Space");
  await save();
  await page.reload();
  for (const name of ["Warm", "Bulk", "Knitted"]) await expect(box(name)).toBeChecked();
});

test("a compare-at price is checked against the price stored now", async () => {
  const { variants } = await twoSizes("Kabat");
  await adminApi(page, "PUT", `/price-lists/${list}/prices`, {
    items: [{ variant_id: variants[0]?.id, amount_minor: 30_000 }],
  });
  await page.getByText("Compare-at prices and price history").click();
  const compareAt = (size: string) =>
    prices().getByLabel(`Compare-at (CZK): ${size}`, { exact: true });
  await compareAt("S").fill("400");
  await compareAt("M").fill("550");
  await page.getByRole("button", { name: "Save product" }).click();
  await expect(prices().getByRole("alert")).toContainText("Regular price (CZK): M.");
  await expect(compareAt("M")).toBeFocused();
  await expect(compareAt("S")).toHaveValue("400.00");
  await expect(price("S")).toHaveValue("300.00");
  await expect(unsaved()).toHaveText("Unsaved changes: 1 price");
});

test("deleting a variant waits until its price and stock are known", async () => {
  await twoSizes("Vesta");
  const history = await hold(page, "**/price-history*", "GET");
  const levels = await hold(page, "**/admin/v1/inventory*", "GET");
  await page.reload();
  const variants = page.getByRole("table", { name: "Options and variants" });
  await variants.getByRole("button", { name: "Remove: M" }).click();
  const confirm = dialog().getByRole("button", { name: "Delete variant" });
  await expect(confirm).toBeDisabled();
  await history.asked();
  history.answer();
  await expect(confirm).toBeDisabled();
  await expect(dialog()).not.toContainText("nothing in stock");
  await levels.asked();
  levels.answer();
  await expect(dialog()).toContainText("M: CZK 600.00, 7 pieces");
  await expect(confirm).toBeEnabled();
  await page.unrouteAll();
});

test("the shop link opens this product, not another one with the same address", async () => {
  sql(
    `UPDATE markets SET locales = '{cs,en}' FROM platform.tenants t
     WHERE t.id = markets.tenant_id AND t.slug = 'editor-${run}' AND markets.is_default`,
  );
  const open = async (locale: string, slug: string) => {
    const product = await adminApi<Stored>(page, "POST", "/products", {
      status: "active",
      translations: [{ locale, name: `Only ${locale}`, slug: `${slug}-${run}` }],
      variants: [{ sku: `ONLY-${locale}-${run}` }],
    });
    await adminApi(page, "PUT", `/price-lists/${list}/prices`, {
      items: [{ variant_id: product.variants[0]?.id, amount_minor: 9_900 }],
    });
    await page.goto(`/products/${product.id}`);
    await expect(page.getByText("Shoppers see it in the shop.")).toBeVisible();
  };
  const view = page.getByRole("link", { name: "View in shop" });
  await open("cs", "shared");
  await expect(view).toHaveAttribute("href", new RegExp(`//[^/]+/p/shared-${run}$`));
  await open("en", "shared");
  const shop = await page.context().newPage();
  await shop.goto((await view.getAttribute("href")) ?? "");
  await expect(shop.getByRole("heading", { name: "Only en", level: 1 })).toBeVisible();
  await shop.close();
  await open("sk", "only");
  await expect(view, "the shop is not in Slovak").toHaveCount(0);
});

test("two price lists in one currency fit on a phone", async () => {
  const { id } = await twoSizes("Plast");
  await adminApi(page, "POST", "/price-lists", {
    code: "wholesale",
    name: "Velkoobchodní odběratelé",
    currency: "CZK",
    market_ids: [],
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`/products/${id}`);
  await prices().getByRole("button", { name: /^M/ }).click();
  await expect(prices().getByLabel("Regular price (Velkoobchodní odběratelé): M")).toBeVisible();
  await page.getByText("Compare-at prices and price history").click();
  const over = await prices()
    .getByRole("table")
    .evaluateAll((tables) =>
      tables.map((t) => t.getBoundingClientRect().width - (t.parentElement?.clientWidth ?? 0)),
    );
  expect(Math.max(...over)).toBeLessThanOrEqual(1);
});
