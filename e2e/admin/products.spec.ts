import { readFile } from "node:fs/promises";
import { expect, type Page, test } from "@playwright/test";
import {
  adminApi,
  assistant,
  expectAccessible,
  hold,
  mainMenu,
  newShop,
  pngFixture,
  run,
  signInOwner,
  sql,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const bag = `Taška na jógu ${run}`;
const mat = `Podložka ${run}`;
const cap = `Čepice ${run}`;
let page: Page;

const row = (name: string | RegExp) => page.getByRole("row", { name });
const saveButton = () => page.getByRole("button", { name: "Save product" });

test.beforeAll(async ({ browser }) => {
  page = await newShop(browser, `products-${run}`);
});

test.afterAll(async () => {
  await page?.context().close();
});

test("without a price list the form says where prices come from", async () => {
  sql(`UPDATE markets SET price_list_id = NULL WHERE tenant_id =
    (SELECT id FROM platform.tenants WHERE slug = 'products-${run}')`);
  await page.goto("/products/new");
  await expect(page.getByRole("heading", { name: "New product" })).toBeVisible();
  await expect(page.getByRole("link", { name: "Create a price list" })).toBeVisible();
  await expect(page.getByText("You can save a draft now and add prices later.")).toBeVisible();
  await expect(page.getByLabel(/^Regular price/)).toHaveCount(0);

  const markets = await adminApi<{ items: { id: string }[] }>(page, "GET", "/markets");
  const lists = await adminApi<{ items: { id: string; name: string }[] }>(
    page,
    "GET",
    "/price-lists",
  );
  await adminApi(page, "PUT", `/price-lists/${lists.items[0]?.id}`, {
    name: lists.items[0]?.name,
    market_ids: markets.items.map((m) => m.id),
  });
  await adminApi(page, "POST", "/categories", {
    parent_id: null,
    translations: [{ locale: "en", name: "Bags", slug: "bags" }],
  });
});

test("a new product gets its picture, price, stock and category in one go", async () => {
  await page.goto("/products/new");
  await page.getByLabel("Name *").fill(bag);
  await page.locator("#media-upload").setInputFiles({
    name: "bag.png",
    mimeType: "image/png",
    buffer: pngFixture(),
  });
  await expect(page.getByRole("listitem", { name: "Image 1" }).getByRole("img")).toBeVisible({
    timeout: 30_000,
  });
  await page.getByLabel("Price (CZK)").fill("abc");
  await page.getByLabel("In stock").fill("12");
  await page.getByLabel("Category").selectOption({ label: "Bags" });
  await page.getByLabel("Status").selectOption({ label: "Active" });
  await expectAccessible(page, "new product");

  const create = page.getByRole("button", { name: "Create product" });
  await create.click();
  await expect(page.getByText("Enter an amount like 129.90.")).toBeVisible();
  await expect(page, "nothing is created from a form with a mistake").toHaveURL(/\/new$/);
  await page.getByLabel("Price (CZK)").fill("1090");
  await create.click();
  await expect(page.getByText("Product created")).toBeVisible();
  await expect(page).toHaveURL(/\/products\/[0-9a-f-]{36}$/);

  await expect(page.getByRole("heading", { name: bag, level: 1 })).toBeVisible();
  const prices = page.getByRole("region", { name: "Price and stock" });
  await expect(prices.getByLabel(/^Regular price \(CZK\)/)).toHaveValue("1090.00");
  await expect(prices.getByLabel(/^In stock/)).toHaveValue("12");
  await expect(page.getByRole("checkbox", { name: "Bags" })).toBeChecked();
  const shop = page.getByRole("link", { name: "View in shop" });
  await expect(shop).toHaveAttribute("href", /products-.*\/p\/taska-na-jogu-/);

  await page.goto("/products");
  await expect(row(bag)).toContainText("Active");
  await expect(row(bag)).toContainText("CZK 1,090.00");
  await expect(row(bag)).toContainText("TASKA-NA-JOGU");
  await expect(row(bag).getByRole("link", { name: /^12\b/ })).toBeVisible();
  await expect(row(bag).locator("img")).toHaveJSProperty("complete", true);
});

test("a taken name is numbered, and a step that fails is named on the product", async () => {
  await page.route("**/admin/v1/price-lists/*/prices", (route) =>
    route.request().method() === "PUT" ? route.abort() : route.fallback(),
  );
  await page.goto("/products/new");
  await page.getByLabel("Name *").fill(bag);
  await page.getByLabel("Price (CZK)").fill("500");
  await page.getByLabel("In stock").fill("3");
  await page.getByRole("button", { name: "Create draft" }).click();
  await expect(page).toHaveURL(/\/products\/[0-9a-f-]{36}$/);
  const notice = page.getByRole("alert").filter({ hasText: "price could not be saved" });
  await expect(notice).toBeVisible();
  const prices = page.getByRole("region", { name: "Price and stock" });
  await expect(prices.getByLabel(/^Regular price \(CZK\)/)).toHaveValue("500");
  await expect(prices.getByLabel(/^In stock/)).toHaveValue("3");
  await page.unroute("**/admin/v1/price-lists/*/prices");
  await expect(page.getByText("Unsaved changes: 1 price")).toBeVisible();
  await saveButton().click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  await expect(notice).toHaveCount(0);
  await expect(prices.getByLabel(/^Regular price \(CZK\)/)).toHaveValue("500.00");
  await expect(page.getByText(/^Unsaved changes/)).toHaveCount(0);

  const variants = page.getByRole("table", { name: "Options and variants" });
  await expect(variants.getByLabel(/^SKU/)).toHaveValue(/-2$/);
  await page.getByLabel("Name *").fill(mat);
  await saveButton().click();
  await expect(page.getByRole("heading", { name: mat, level: 1 })).toBeVisible();
});

test("a refused save opens the folded part that holds the mistake", async () => {
  const safety = page.getByRole("region", { name: "Product safety" });
  await expect(safety.getByText("Not filled in")).toBeVisible();
  await expect(safety.getByLabel("Postal address").first()).toBeHidden();
  await safety.getByText("Product safety").click();
  await safety.getByLabel("Name", { exact: true }).first().fill("Maker");
  await safety.getByText("Product safety").first().click();
  await expect(safety.getByLabel("Postal address").first()).toBeHidden();
  await saveButton().click();
  await expect(safety.getByRole("alert")).toContainText("needs a name, an address and an email");
  await expect(safety.getByLabel("Postal address").first()).toBeVisible();
  await expectAccessible(page, "product with a refused part");

  await safety.getByLabel("Postal address").first().fill("Brno");
  await safety.getByLabel("Email", { exact: true }).first().fill("maker@example.test");
  await saveButton().click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  await expect(safety.getByRole("alert")).toHaveCount(0);
  await page.reload();
  await expect(safety.locator("summary")).toContainText("Maker");
});

const ids = async () =>
  (await adminApi<{ items: { id: string }[] }>(page, "GET", "/products")).items.map((p) => p.id);

test("several products change status, and a refused one is named", async () => {
  const empty = `Prázdný ${run}`;
  await adminApi(page, "POST", "/products", {
    translations: [{ locale: "cs", name: empty, slug: `prazdny-${run}` }],
  });
  await page.goto("/products");
  const selected = page.getByRole("region", { name: "Selected products" });
  await expect(selected).toHaveCount(0);
  for (const name of [empty, mat])
    await page.getByRole("checkbox", { name: `Select ${name}` }).press("Space");
  await expect(selected).toContainText("2 selected");
  await expectAccessible(page, "products selected");
  await page.setViewportSize({ width: 1280, height: 320 });
  await page.getByRole("heading", { name: "Products", level: 1 }).scrollIntoViewIfNeeded();
  await expect(selected, "the actions stay in view").toBeInViewport({ ratio: 1 });
  await page.setViewportSize({ width: 1280, height: 860 });

  await selected.getByRole("button", { name: "Set as active" }).click();
  const refused = page.getByRole("alert").filter({ hasText: "1 product was not changed" });
  await expect(refused).toContainText(`${empty}: An active product needs at least one variant.`);
  await expect(row(mat)).toContainText("Active");
  await expect(row(empty)).toContainText("Draft");
  await expect(selected, "the refused product stays selected").toContainText("1 selected");

  await page.getByRole("checkbox", { name: "Select all 3" }).press("Space");
  await expect(selected).toContainText("3 selected");
  await selected.getByRole("button", { name: "Archive" }).click();
  await expect(page.getByText("3 products changed")).toBeVisible();
  await expect(selected).toHaveCount(0);
  await expect(page.getByRole("cell", { name: "Archived" })).toHaveCount(3);
  await adminApi(page, "POST", "/products/status", { ids: await ids(), status: "draft" });
});

test("collections promise no place on the home page, and a schedule names its last year", async () => {
  const at = (iso: string) => page.evaluate((local) => new Date(local).toISOString(), iso);
  const [product, second] = await ids();
  const seasonal = async (name: string, from: string, to: string) =>
    adminApi(page, "POST", "/collections", {
      name,
      title_i18n: {},
      kind: "seasonal",
      starts_at: await at(from),
      ends_at: await at(to),
      product_ids: [product, second],
    });
  await seasonal("Older", "2026-01-01T00:00", "2099-02-28T00:00");
  await seasonal("Newer", "2026-02-01T00:00", "2099-03-31T10:00");
  await page.route("**/recommendations/explain?*", (route) =>
    route.fulfill({
      json: {
        ...{ personalization: false, affinity: null, names: {} },
        result: {
          ...{ chain: ["seasonal"], strategy: "seasonal", title: "Newer" },
          skipped: [{ product_id: second, strategy: "seasonal", reason: "out_of_stock" }],
          items: [{ product: { id: product }, strategy: "seasonal", score: 1 }],
        },
      },
    }),
  );
  await page.goto("/collections");
  await expect(row("Older")).toContainText("Open now");
  await expect(row("Older")).toContainText("Ends at the start of Feb 28, 2099");
  await expect(row("Newer")).toContainText(
    "1 product on the home page now, 1 left out: out of stock",
  );
  await expect(row("Older")).toContainText("not on the home page now");
  await expect(
    page.getByText(
      "The home page shows up to eight products that can be bought, from the newest open seasonal collection first.",
    ),
  ).toBeVisible();
  await expectAccessible(page, "collections");
  await page.unroute("**/recommendations/explain?*");
});

test("stock is found by name and changed in the row with a reason", async () => {
  await page.goto("/products");
  await expect(page.getByRole("columnheader", { name: "Total stock" })).toBeVisible();
  await page.goto("/inventory");
  await expect(
    page.getByText("In stock: enter the new total, or +5 or −3.", { exact: false }),
  ).toBeVisible();
  await expect(row(mat)).toBeVisible();
  await page.getByLabel("Search by name or SKU").fill("jógu");
  await expect(row(mat)).toHaveCount(0);
  await expect(page).toHaveURL(/q=j/);

  const count = row(bag).getByLabel(`In stock: ${bag}`);
  const reason = page.getByLabel("Reason", { exact: true });
  await count.fill("7");
  await expect(reason.locator("option:checked")).toHaveText("New count");
  await count.fill("-2");
  await expect(reason.locator("option:checked")).toHaveText("Damaged or lost");
  await count.fill("+x");
  await expect(reason.locator("option:checked")).toHaveText("Delivery");
  await page.getByRole("button", { name: "Save stock" }).click();
  await expect(page.getByText("Enter a whole number.")).toBeVisible();
  await count.fill("+5");
  await expect(page.getByText("In stock after saving 17, available 17")).toBeVisible();
  await expect(page.getByText("Changes the stock at once.")).toBeVisible();
  await expectAccessible(page, "inventory change");
  await count.press("Enter");
  await expect(page.getByText("Stock updated")).toBeVisible();
  await expect(count).toHaveValue("17");
  await expect(count).toBeFocused();
  await expect(reason).toHaveCount(0);
  await expect(page.getByText("Saved. In stock 17, available 17")).toBeVisible();

  await count.fill("-40");
  await count.press("Enter");
  await expect(page.getByText("There are 17 in stock now and 0 of them reserved")).toBeVisible();
  await page.getByRole("button", { name: "Cancel" }).click();
  await count.fill("16");
  await reason.selectOption({ label: "Other" });
  await count.press("Enter");
  await expect(page.getByText("Write the reason.")).toBeVisible();
  await page.getByLabel("Your reason").fill("Gift for the staff");
  await page.getByLabel("Your reason").press("Enter");
  await expect(count).toHaveValue("16");
  await expect(page.getByRole("button", { name: "Save stock" })).toHaveCount(0);

  const answered = page.waitForResponse(
    (r) => r.request().method() === "POST" && r.url().endsWith("/adjustments"),
  );
  await page.route("**/adjustments", async (route) => {
    await new Promise((done) => setTimeout(done, 1_000));
    await route.fallback();
  });
  await count.fill("15");
  await count.press("Enter");
  await count.fill("14");
  await answered;
  await expect(page.getByRole("button", { name: "Save stock" })).toBeEnabled();
  await expect(count, "typed while the last change was being saved").toHaveValue("14");
  await page.unroute("**/adjustments");

  await count.fill("0");
  await page.getByRole("button", { name: "Save stock" }).click();
  await expect(count).toHaveValue("0");
  await page.getByRole("button", { name: "Add filter" }).click();
  const filters = page.getByRole("dialog", { name: "Filter stock" });
  await filters.getByRole("tab", { name: "Stock level" }).click();
  await filters.getByRole("checkbox", { name: "Out of stock", exact: true }).press("Space");
  await expect(page).toHaveURL(/state=out/);
  await expectAccessible(page, "inventory filters");
  await page.keyboard.press("Escape");
  await expect(row(bag)).toBeVisible();

  const menu = page.getByRole("button", { name: `Actions: ${bag}` });
  await menu.click();
  await page.getByRole("menuitem", { name: "Stock history" }).click();
  const history = page.getByRole("dialog");
  await expect(history.getByRole("row", { name: /Delivery/ })).toContainText("+5");
  await expect(history.getByRole("row", { name: /Gift for the staff/ })).toContainText("-1");
  await expect(history.getByRole("row", { name: /Opening stock/ })).toContainText("+12");
  await page.keyboard.press("Escape");
  await menu.click();
  await page.getByRole("menuitem", { name: "Stop tracking stock" }).click();
  await expect(page.getByText("Stock settings saved")).toBeVisible();
  await expect(row(bag), "untracked stock is never out").toHaveCount(0);
  await page.getByRole("button", { name: "Remove filter: Stock level" }).click();
  await expect(row(bag)).toContainText("Not tracked");
  await count.fill("4");
  await expect(page.getByText("In stock after saving 4", { exact: true })).toBeVisible();
  await count.press("Enter");
  await expect(count).toHaveValue("4");
  await menu.click();
  await page.getByRole("menuitem", { name: "Sell even when out of stock" }).click();
  await expect(row(bag)).toContainText("Sold even when out of stock");
  await menu.click();
  await page.getByRole("menuitem", { name: "Track stock" }).click();
  await expect(row(bag)).not.toContainText("Not tracked");
  await expect(row(bag)).toContainText("Sold even when out of stock");

  await page.goto("/inventory?allow_backorder=true");
  await expect(row(bag)).toBeVisible();
  await expect(row(mat)).toHaveCount(0);
  const file = page.waitForEvent("download");
  await page.getByRole("button", { name: "Export 1 variant" }).click();
  expect((await file).suggestedFilename()).toMatch(/^stock-\d{4}-\d{2}-\d{2}\.csv$/);
  const csv = await readFile(await (await file).path(), "utf8");
  expect(csv.trimEnd().split("\r\n")).toEqual([
    "\uFEFFProduct;Variant;Code (SKU);In stock;Reserved;Available;Stock level;Sold even when out of stock",
    expect.stringContaining(";4;0;4;Running low;Yes"),
  ]);
});

test("products are filtered from the address or the panel and come out as a table", async () => {
  await page.goto("/products?status=draft&category=");
  await expect(row(bag)).toBeVisible();
  const chips = page.getByRole("list", { name: "Filter products" }).getByRole("listitem");
  await expect(chips).toHaveText([/Status: Draft/]);

  await page.getByRole("button", { name: "Add filter" }).click();
  const panel = page.getByRole("dialog", { name: "Filter products" });
  await panel.getByRole("tab", { name: "Price" }).click();
  await panel.getByLabel("From (CZK)").fill("2000");
  await panel.getByLabel("To (CZK)").fill("1000");
  await panel.getByRole("button", { name: "Apply" }).click();
  await expect(panel.getByRole("alert")).toBeVisible();
  await panel.getByLabel("From (CZK)").fill("1000");
  await panel.getByLabel("To (CZK)").fill("1100");
  await panel.getByRole("button", { name: "Apply" }).click();
  await expect(page).toHaveURL(/[?&]status=draft(&|$)/);
  await expect(page).toHaveURL(/[?&]market_id=[0-9a-f-]{36}(&|$)/);
  await expect(page).toHaveURL(/[?&]price_min=100000(&|$)/);
  await expect(page).toHaveURL(/[?&]price_max=110000(&|$)/);
  await expectAccessible(page, "product filters");
  await panel.getByRole("button", { name: "Done" }).click();
  await expect(row(bag)).toBeVisible();
  await expect(row(mat)).toHaveCount(0);

  const file = page.waitForEvent("download");
  await page.getByRole("button", { name: "Export", exact: true }).click();
  await page.getByRole("menuitem", { name: "Table to read: 1 product" }).click();
  expect((await file).suggestedFilename()).toMatch(/^products-\d{4}-\d{2}-\d{2}\.csv$/);
  const csv = await readFile(await (await file).path(), "utf8");
  expect(csv.startsWith("\uFEFFName;Code (SKU);Status;Brand;")).toBe(true);
  expect(csv.trimEnd().split("\r\n")).toHaveLength(2);
  expect(csv).toContain(`\r\n${bag};`);

  await page.getByRole("checkbox", { name: `Select ${bag}`, exact: true }).press("Space");
  const chosen = page.waitForRequest("**/admin/v1/products/export");
  await page.getByRole("button", { name: "Export", exact: true }).click();
  await page.getByRole("menuitem", { name: "Table to read: 1 selected product" }).click();
  expect((await chosen).postDataJSON()).toMatchObject({
    filter: { status: ["draft"], market_id: expect.any(String), price_max: 110000 },
    ids: [expect.any(String)],
  });
  await page.getByRole("button", { name: "Clear selection" }).click();

  await page.getByRole("button", { name: "Export", exact: true }).click();
  await page.getByRole("menuitem", { name: /^File to edit and import back/ }).click();
  await expect(page).toHaveURL("/data/imports?kind=products");
  await expect(page.getByLabel("What to import").locator("option:checked")).toHaveText("Products");
  await expect(page.getByText("This file is for bulk changes")).toBeVisible();
});

test("Home counts what runs out and opens exactly that list", async () => {
  const listed = async () => {
    const query = "/products?status=active&stock=low&allow_backorder=false";
    return (await adminApi<{ total: number }>(page, "GET", query)).total;
  };
  const all = await adminApi<{ items: { id: string; variant_count: number }[] }>(
    page,
    "GET",
    "/products",
  );
  const sellable = all.items.filter((p) => p.variant_count > 0).map((p) => p.id);
  await adminApi(page, "POST", "/products/status", { ids: sellable, status: "active" });
  const levels = await adminApi<{ items: { variant_id: string; product_id: string }[] }>(
    page,
    "GET",
    "/inventory?allow_backorder=false",
  );
  const [first] = levels.items;
  await adminApi(page, "POST", `/inventory/${first?.variant_id}/adjustments`, { on_hand: 2 });
  const count = await listed();
  expect(count).toBeGreaterThan(0);

  await page.goto("/");
  const work = page.getByRole("region", { name: "Waiting for you" });
  await work
    .getByRole("link", { name: new RegExp(`^${count} products? (is|are) running low`) })
    .click();
  await expect(page).toHaveURL("/products?status=active&stock=low&allow_backorder=false");
  await expect(page.getByRole("status").filter({ hasText: /^\d+ products?$/ })).toHaveText(
    new RegExp(`^${count} product`),
  );
  await expect(row(/Running low/).first()).toBeVisible();
  const view = (name: string) => page.getByRole("tab", { name, exact: true });
  await expect(view(`Running low ${count}`)).toHaveAttribute("aria-selected", "true");
  const chips = page.getByRole("list", { name: "Filter products" }).getByRole("listitem");
  await expect(chips).toHaveCount(0);
  await page.getByRole("button", { name: "Add filter" }).click();
  const panel = page.getByRole("dialog", { name: "Filter products" });
  await panel.getByRole("tab", { name: "Stock level" }).click();
  const soldOut = panel.getByRole("checkbox", { name: "Out of stock", exact: true });
  await soldOut.press("Space");
  await expect(view("All")).toHaveAttribute("aria-selected", "true");
  await expect(chips).toHaveCount(3);
  await soldOut.press("Space");
  await expect(view(`Running low ${count}`)).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Escape");
  await expectAccessible(page, "products to restock");
  await view("Out of stock").click();
  for (const own of [
    /[?&]status=active(&|$)/,
    /[?&]stock=out(&|$)/,
    /[?&]allow_backorder=false(&|$)/,
  ])
    await expect(page).toHaveURL(own);
  await view("All").click();
  await expect(page).toHaveURL("/products");
  await view(`Running low ${count}`).click();
  await expect(page).toHaveURL(/[?&]stock=low(&|$)/);
  const menu = mainMenu(page).getByRole("link", { name: "Products", exact: true });
  await expect(menu).toHaveAccessibleDescription(`Waiting for you: ${count}`);

  await page.goto(`/inventory?product=${first?.product_id}&state=low`);
  await page
    .getByLabel(/^In stock: /)
    .first()
    .fill("40");
  await page
    .getByLabel(/^In stock: /)
    .first()
    .press("Enter");
  await expect(page.getByText("Stock updated")).toBeVisible();
  const left = await listed();
  expect(left).toBe(count - 1);
  await expect(menu).toHaveAccessibleDescription(left ? `Waiting for you: ${left}` : "");
});

test("no catalogue table is wider than its frame, on a phone and beside the assistant", async ({
  browser,
}) => {
  test.setTimeout(120_000);
  const demo = await signInOwner(browser);
  await demo.goto("/products");
  const product = demo.getByRole("main").getByRole("table").getByRole("link").first();
  const paths = [
    "/products",
    (await product.getAttribute("href")) ?? "",
    "/products/new",
    "/inventory",
    "/categories",
    "/parameters",
    "/collections",
  ];
  const wide = async (at: "390 px" | "assistant") => {
    const found: string[] = [];
    for (const path of paths) {
      await demo.goto(path);
      await expect(demo.getByRole("heading", { level: 1 })).toBeVisible();
      await demo.waitForLoadState("networkidle");
      const order = demo.getByRole("button", { name: "Change order" });
      if (await order.count()) await order.click();
      if (at === "assistant") {
        await demo.getByRole("button", { name: "Assistant", exact: true }).click();
        await expect(assistant(demo)).toBeVisible();
      }
      await demo.evaluate(() => {
        for (const fold of Array.from(document.querySelectorAll("main details")))
          fold.toggleAttribute("open", true);
      });
      const over = await demo.evaluate(() =>
        Array.from(document.querySelectorAll("main table"))
          .map((t) => t.getBoundingClientRect().width - (t.parentElement?.clientWidth ?? 0))
          .filter((d) => d > 1),
      );
      if (over.length) found.push(`${path} ${at}: ${over.join(", ")}`);
    }
    return found;
  };
  await demo.setViewportSize({ width: 390, height: 844 });
  expect(await wide("390 px")).toEqual([]);
  await demo.setViewportSize({ width: 1440, height: 900 });
  expect(await wide("assistant")).toEqual([]);
  await demo.context().close();
});

test("a product is created only after its picture is uploaded", async () => {
  await page.goto("/products/new");
  const upload = await hold(page, "**/admin/v1/assets/uploads", "POST");
  const create = page.getByRole("button", { name: "Create draft" });
  await page.getByLabel("Name *").fill(cap);
  await page.locator("#media-upload").setInputFiles({
    name: "cap.png",
    mimeType: "image/png",
    buffer: pngFixture(),
  });
  await upload.asked();
  await expect(create).toBeDisabled();
  await expect(page.getByText("You can save when the pictures are uploaded.")).toBeVisible();
  await page.getByLabel("Name *").press("Enter");
  await expect(page).toHaveURL(/\/new$/);
  upload.answer();
  await expect(create).toBeEnabled();
  await page.unrouteAll();
  await create.click();
  await expect(page).toHaveURL(/\/products\/[0-9a-f-]{36}$/);
  await expect(page.getByRole("listitem", { name: "Image 1" })).toBeVisible();
});

test("the hint of a second price names the markets it is for, not its currency", async () => {
  const market = await adminApi(page, "POST", "/markets", {
    code: "pl",
    name: "Polsko",
    country_codes: ["PL"],
    currency: "CZK",
    default_locale: "cs",
    locales: ["cs"],
  });
  await adminApi(page, "POST", "/price-lists", {
    code: "second",
    name: "Second",
    currency: "CZK",
    market_ids: [market.id],
  });
  await page.goto("/products/new");
  await expect(page.getByLabel("Price (Second)")).toHaveAccessibleDescription(
    "With VAT. Left empty, the product is not sold in: Polsko.",
  );
});
