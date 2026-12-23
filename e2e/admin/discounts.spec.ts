import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, rowAction, run, signInOwner, sql } from "./support.ts";

test.describe.configure({ mode: "serial" });

const demo = "(SELECT id FROM platform.tenants WHERE slug = 'demo')";
const list = `Outlet ${run}`;

let page: Page;

test.beforeAll(async ({ browser }) => {
  page = await signInOwner(browser);
  await expect(page.getByRole("heading", { name: "Home", level: 1 })).toBeVisible();
});

test.afterAll(async () => {
  await page.context().close();
});

const main = () => page.getByRole("main");
const search = () => page.getByRole("searchbox", { name: "Search products or SKU" });
const row = (name: string) => main().locator("tbody tr").filter({ hasText: name });
const bar = () => page.getByRole("status").filter({ hasText: /prices? changed/ });
const prices = () =>
  sql(`SELECT vp.amount_minor, count(*) FROM variant_prices vp
       JOIN price_lists l ON l.id = vp.price_list_id
       WHERE l.tenant_id = ${demo} AND l.name = '${list}' GROUP BY 1 ORDER BY 1`);

test("a new price list opens with the shop's products, none of them priced", async () => {
  await page.goto("/price-lists");
  await page.getByRole("button", { name: "New price list" }).click();
  const dialog = page.getByRole("dialog", { name: "New price list" });
  await dialog.getByLabel("Name").fill(list);
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("heading", { name: list, level: 1 })).toBeVisible();
  await expect(
    main()
      .getByRole("status")
      .filter({ hasText: /^\d+ products$/ }),
  ).toBeVisible();
  await expect(main().getByPlaceholder("Not sold").first()).toBeVisible();
  await expectAccessible(page, "price list");
});

test("typed prices survive a search and are saved together", async () => {
  await search().fill("Henley");
  await expect(main().locator("tbody tr")).toHaveCount(1);
  const henley = page.getByLabel("Price of all variants: Tričko Henley");
  await henley.fill("abc");
  await expect(main()).toContainText("Some amounts cannot be read");
  await expect(page.getByRole("button", { name: "Save prices" })).toBeDisabled();
  await henley.fill("499,90");
  await expect(bar()).toBeVisible();

  await search().fill("Ledvinka");
  await expect(row("Ledvinka").first()).toBeVisible();
  await row("Ledvinka")
    .first()
    .getByRole("button", { name: /variants/ })
    .click();
  const variant = page.getByLabel(/^Price: Ledvinka, /).first();
  await variant.fill("299");
  await expect(page.getByLabel("Price of all variants: Ledvinka")).toHaveAttribute(
    "placeholder",
    "Differs",
  );
  await expectAccessible(page, "typed prices");

  await search().fill("Henley");
  await expect(henley).toHaveValue("499,90");
  await page.getByRole("button", { name: "Save prices" }).click();
  await expect(page.getByText("Prices saved")).toBeVisible();
  await expect(bar()).toHaveCount(0);
  const saved = prices().split("\n");
  expect(saved[0]).toBe("29900|1");
  expect(saved[1]).toMatch(/^49990\|\d+$/);

  await page.reload();
  await search().fill("Henley");
  await expect(henley).toHaveValue("499.90");
});

test("an equal amount and an emptied field change nothing", async () => {
  const henley = page.getByLabel("Price of all variants: Tričko Henley");
  await henley.fill("499,9");
  await expect(bar()).toHaveCount(0);
  await henley.fill("");
  await expect(bar()).toHaveCount(0);
  await henley.blur();
  await expect(henley).toHaveValue("499.90");
  await henley.fill("450");
  await expect(bar()).toBeVisible();
  await page.getByRole("button", { name: "Discard" }).click();
  await expect(henley).toHaveValue("499.90");
});

test("what has no price is one tab away, and a price can be taken off the list", async () => {
  await page.getByRole("tab", { name: "Without a price" }).click();
  await expect(page.getByText("No product found")).toBeVisible();
  await page.getByRole("tab", { name: "All products" }).click();
  await search().fill("Ledvinka");
  await row("Ledvinka")
    .first()
    .getByRole("button", { name: /variants/ })
    .click();
  const sold = await main()
    .getByRole("button", { name: /^More actions: Ledvinka, / })
    .getAttribute("aria-label");
  const goods = (sold ?? "").replace("More actions: ", "");
  await rowAction(page, goods, "Stop selling here");
  await page.getByRole("dialog").getByRole("button", { name: "Stop selling here" }).click();
  await expect(page.getByText("No longer sold for this list")).toBeVisible();
  expect(prices()).not.toContain("29900|1");
});

test("a sale names what it applies to and when it ends", async () => {
  const name = `Výprodej ${run}`;
  await page.goto("/sales");
  await page.getByRole("button", { name: "New sale" }).first().click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill(name);
  await dialog.getByLabel("Discount (%)").fill("5");
  // It starts in the future, so the prices other specs read stay as they are.
  const at = (days: number) => {
    const d = new Date(Date.now() + days * 86_400_000);
    return new Date(d.getTime() - d.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
  };
  await dialog.getByLabel("Starts").fill(at(300));
  await dialog.getByLabel("Ends").fill(at(310));
  await dialog.getByLabel("Applies to").selectOption("selected");
  await dialog.getByRole("searchbox", { name: "Find products" }).fill("Henley");
  await dialog.getByText("Tričko Henley").click();
  await expectAccessible(page, "sale dialog");
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(dialog).toBeHidden();
  await expect(row(name)).toContainText("Tričko Henley");
  await expect(row(name)).toContainText("Scheduled");
  await expect(row(name)).toContainText("Starts ");
  await expect(row(name)).toContainText("−5 %");
  await rowAction(page, name, "Delete");
  await page.getByRole("dialog").getByRole("button", { name: "Delete", exact: true }).click();
  await expect(row(name)).toHaveCount(0);
});

test("a coupon says how often it was used and when it ends", async () => {
  const code = `POUZITY${run}`.toUpperCase();
  sql(`INSERT INTO coupons (tenant_id, code, kind, value, usage_limit, used_count, ends_at, published)
       VALUES (${demo}, '${code}', 'percent', 1000, NULL, 12, now() + interval '3 days', false)`);
  await page.goto("/coupons");
  await expect(row(code)).toContainText("Used 12 times");
  await expect(row(code)).toContainText("Active");
  await expect(row(code)).toContainText("Ends in 3 days");
  await row(code).getByRole("button", { name: code, exact: true }).click();
  const dialog = page.getByRole("dialog", { name: code });
  await dialog.getByText("Conditions and limits").click();
  await dialog.getByLabel("Uses in total").fill("12");
  await expectAccessible(page, "coupon dialog");
  await dialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(row(code)).toContainText("Used 12 of 12 times");
  await expect(row(code)).toContainText("Used up");
  sql(`DELETE FROM coupons WHERE code = '${code}'`);
});
