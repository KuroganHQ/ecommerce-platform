import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  assistant,
  createTenant,
  env,
  expectAccessible,
  magicLink,
  pngFixture,
  run,
  signInOwner,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const API = `http://api.localhost:${env("HTTP_PORT", "8080")}`;
const owner = `products-${run}@example.test`;
const bag = `Taška na jógu ${run}`;
const mat = `Podložka ${run}`;
let context: BrowserContext;
let page: Page;

async function api(method: string, path: string, body: unknown): Promise<{ id: string }> {
  const answer = await page.evaluate(
    async ([url, verb, payload]) => {
      const { token } = await (await fetch("/api/auth/token")).json();
      const res = await fetch(url, {
        method: verb,
        headers: {
          authorization: `Bearer ${token}`,
          "content-type": "application/json",
          "x-tenant-id": localStorage.getItem("admin.tenant") ?? "",
        },
        body: payload,
      });
      return { ok: res.ok, status: res.status, text: await res.text() };
    },
    [`${API}/admin/v1${path}`, method, JSON.stringify(body)] as const,
  );
  expect(answer.ok, `${method} ${path}: ${answer.status} ${answer.text}`).toBe(true);
  return JSON.parse(answer.text);
}

const row = (name: string | RegExp) => page.getByRole("row", { name });

test.beforeAll(async ({ browser }) => {
  createTenant(`products-${run}`, `Products ${run}`, owner);
  context = await testContext(browser);
  page = await context.newPage();
  await useEnglish(page);
  await page.goto("/login");
  const since = new Date(Date.now() - 1000);
  await page.getByLabel("Email").fill(owner);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await page.goto(await magicLink(owner, since));
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
});

test.afterAll(async () => {
  await context?.close();
});

test("without a price list the form says where prices come from", async () => {
  await page.goto("/products/new");
  await expect(page.getByRole("heading", { name: "New product" })).toBeVisible();
  await expect(page.getByRole("link", { name: "Create a price list" })).toBeVisible();
  await expect(page.getByLabel(/^Price/)).toHaveCount(0);

  const markets = await page.evaluate(
    async ([url]) => {
      const { token } = await (await fetch("/api/auth/token")).json();
      const tenant = localStorage.getItem("admin.tenant") ?? "";
      const headers = { authorization: `Bearer ${token}`, "x-tenant-id": tenant };
      return (await (await fetch(url, { headers })).json()).items as { id: string }[];
    },
    [`${API}/admin/v1/markets`] as const,
  );
  await api("POST", "/price-lists", {
    code: "retail",
    name: "Retail",
    currency: "CZK",
    market_ids: markets.map((m) => m.id),
  });
  await api("POST", "/categories", {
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
  await expect(prices.getByLabel(/^Price \(CZK\)/)).toHaveValue("1090.00");
  await expect(prices.getByLabel(/^In stock/)).toHaveValue("12");
  await expect(page.getByRole("checkbox", { name: "Bags" })).toBeChecked();
  const shop = page.getByRole("link", { name: "View in shop" });
  await expect(shop).toHaveAttribute("href", /products-.*\/p\/taska-na-jogu-/);

  await page.goto("/products");
  await expect(row(bag)).toContainText("Active");
  await expect(row(bag)).toContainText("CZK 1,090.00");
  await expect(row(bag).getByRole("cell", { name: "12", exact: true })).toBeVisible();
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
  await page.getByRole("button", { name: "Create product" }).click();
  await expect(page).toHaveURL(/\/products\/[0-9a-f-]{36}$/);
  const notice = page.getByRole("alert").filter({ hasText: "price could not be saved" });
  await expect(notice).toBeVisible();
  const prices = page.getByRole("region", { name: "Price and stock" });
  await expect(prices.getByLabel(/^Price \(CZK\)/)).toHaveValue("500");
  await expect(prices.getByLabel(/^In stock/)).toHaveValue("3");
  await page.unroute("**/admin/v1/price-lists/*/prices");
  await prices.getByRole("button", { name: "Save prices" }).click();
  await expect(page.getByText("Prices saved")).toBeVisible();
  await expect(notice).toHaveCount(0);

  const variants = page.getByRole("table", { name: "Options and variants" });
  await expect(variants.getByLabel(/^SKU/)).toHaveValue(/-2$/);
  await page.getByLabel("Name *").fill(mat);
  await page.getByRole("button", { name: "Save product" }).click();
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
  await page.getByRole("button", { name: "Save product" }).click();
  await expect(safety.getByRole("alert")).toContainText("needs a name, an address and an email");
  await expect(safety.getByLabel("Postal address").first()).toBeVisible();
  await expectAccessible(page, "product with a refused part");

  await safety.getByLabel("Postal address").first().fill("Brno");
  await safety.getByLabel("Email", { exact: true }).first().fill("maker@example.test");
  await page.getByRole("button", { name: "Save product" }).click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  await expect(safety.getByRole("alert")).toHaveCount(0);
  await page.reload();
  await expect(safety.locator("summary")).toContainText("Maker");
});

test("several products change status, and a refused one is named", async () => {
  const empty = `Prázdný ${run}`;
  await api("POST", "/products", {
    translations: [{ locale: "cs", name: empty, slug: `prazdny-${run}` }],
  });
  await page.goto("/products");
  const selected = page.getByRole("region", { name: "Selected products" });
  await expect(selected).toHaveCount(0);
  for (const name of [empty, mat])
    await page.getByRole("checkbox", { name: `Select ${name}` }).press("Space");
  await expect(selected).toContainText("2 selected");
  await expectAccessible(page, "products selected");

  await selected.getByRole("button", { name: "Set as active" }).click();
  const refused = page.getByRole("alert").filter({ hasText: "1 product was not changed" });
  await expect(refused).toContainText(`${empty}: An active product needs at least one variant.`);
  await expect(row(mat)).toContainText("Active");
  await expect(row(empty)).toContainText("Draft");
  await expect(selected, "the refused product stays selected").toContainText("1 selected");

  await page.getByRole("checkbox", { name: "Select all" }).press("Space");
  await expect(selected).toContainText("3 selected");
  await selected.getByRole("button", { name: "Archive" }).click();
  await expect(page.getByText("3 products changed")).toBeVisible();
  await expect(selected).toHaveCount(0);
  await expect(page.getByRole("cell", { name: "Archived" })).toHaveCount(3);
});

test("stock is found by name and changed in the row with a reason", async () => {
  await page.goto("/inventory");
  await expect(row(mat)).toBeVisible();
  await page.getByLabel("Search by name or SKU").fill("jógu");
  await expect(row(mat)).toHaveCount(0);
  await expect(page).toHaveURL(/q=j/);

  const count = row(bag).getByLabel(`In stock: ${bag}`);
  await count.fill("+x");
  await page.getByLabel(/^Reason/).fill("Delivery");
  await page.getByRole("button", { name: "Save stock" }).click();
  await expect(page.getByText("Enter a whole number.")).toBeVisible();
  await count.fill("+5");
  await expect(page.getByText("12 → 17")).toBeVisible();
  await expectAccessible(page, "inventory change");
  await page.keyboard.press("Enter");
  await expect(page.getByText("Stock updated")).toBeVisible();
  await expect(count).toHaveValue("17");
  await expect(count).toBeFocused();
  await expect(page.getByLabel(/^Reason/)).toHaveCount(0);

  await count.fill("0");
  await page.getByRole("button", { name: "Save stock" }).click();
  await expect(count).toHaveValue("0");
  await page.getByText("Out of stock", { exact: true }).first().click();
  await expect(page).toHaveURL(/state=out/);
  await expect(row(bag)).toBeVisible();

  const menu = page.getByRole("button", { name: `Actions: ${bag}` });
  await menu.click();
  await page.getByRole("menuitem", { name: "Stock history" }).click();
  const history = page.getByRole("dialog");
  await expect(history.getByRole("row", { name: /Delivery/ })).toContainText("+5");
  await page.keyboard.press("Escape");
  await menu.click();
  await page.getByRole("menuitem", { name: "Stop tracking stock" }).click();
  await expect(page.getByText("Stock settings saved")).toBeVisible();
  await expect(row(bag), "untracked stock is never out").toHaveCount(0);
  await page.getByText("All", { exact: true }).click();
  await expect(row(bag)).toContainText("Not tracked");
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
