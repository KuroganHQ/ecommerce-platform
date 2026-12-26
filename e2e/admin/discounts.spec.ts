import { readFile } from "node:fs/promises";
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
  await expect(page.getByRole("button", { name: "Save prices" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Save prices" })).toBeDisabled();
  await expectAccessible(page, "price list");
});

test("typed prices survive a search and are saved together", async () => {
  await search().fill("Henley");
  await expect(main().locator("tbody tr")).toHaveCount(1);
  const henley = page.getByLabel("Price of all variants: Tričko Henley");
  await henley.fill("abc");
  await expect(henley).toHaveAttribute("aria-invalid", "true");
  await expect(row("Tričko Henley")).toContainText("Enter an amount like 129.90.");
  await expect(main()).toContainText("prices cannot be saved");
  await expect(page.getByRole("button", { name: "Save prices" })).toBeDisabled();
  await henley.fill("499,90");
  await expect(bar()).toBeVisible();
  await expect(row("Tričko Henley")).toContainText(/Changes all \d+ variants/);

  await search().fill("Ledvinka");
  await expect(row("Ledvinka").first()).toBeVisible();
  await row("Ledvinka")
    .first()
    .getByRole("button", { name: /^Show variants/ })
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
  await expect(row("Tričko Henley")).toContainText(/Saved for all \d+ variants/);
  const saved = prices().split("\n");
  expect(saved[0]).toBe("29900|1");
  expect(saved[1]).toMatch(/^49990\|\d+$/);

  await page.reload();
  await search().fill("Henley");
  await expect(henley).toHaveValue("499.90");
});

test("the bar leads to the field that cannot be saved, wherever it is", async () => {
  await search().fill("Henley");
  const henley = page.getByLabel("Price of all variants: Tričko Henley");
  await henley.fill("4x9");
  await search().fill("Ledvinka");
  await expect(row("Ledvinka").first()).toBeVisible();
  await page.getByRole("button", { name: "Show the first one" }).click();
  await expect(henley).toBeFocused();
  await expect(henley).toHaveValue("4x9");
  await page.getByRole("button", { name: "Discard" }).click();
});

const wrongVariants = async () => {
  await search().fill("Ledvinka");
  const product = row("Ledvinka").first();
  await product.getByRole("button", { name: /^Show variants/ }).click();
  const fields = page.getByLabel(/^Price: Ledvinka, /);
  await fields.nth(1).fill("1y");
  await fields.nth(0).fill("2x");
  await product.getByRole("button", { name: /^Hide variants/ }).click();
  return fields.first();
};

test("two different wrong prices of one product: the way leads to the first of them", async () => {
  await page.reload();
  const first = await wrongVariants();
  await page.getByRole("button", { name: /^Show (it|the first one)$/ }).click();
  await expect(first).toBeFocused();
  await expect(main()).toContainText(
    "2 prices cannot be saved. Ledvinka: Enter an amount like 129.90.",
  );
  await page.getByRole("button", { name: "Discard" }).click();
});

test("typed prices wait while the person looks at the product", async () => {
  await page.reload();
  const first = await wrongVariants();
  await row("Ledvinka").first().getByRole("link", { name: "Ledvinka" }).click();
  await expect(page.getByRole("heading", { name: "Ledvinka", level: 1 })).toBeVisible();
  await page.goBack();
  await expect(main()).toContainText("2 prices cannot be saved");
  await page.getByRole("button", { name: /^Show (it|the first one)$/ }).click();
  await expect(first).toHaveValue("2x");
  await page.getByRole("button", { name: "Discard" }).click();
});

test("saving an amount leaves the price before the discount alone", async () => {
  const ofList = `price_list_id = (SELECT id FROM price_lists WHERE name = '${list}')`;
  await page.reload();
  await search().fill("Henley");
  const henley = page.getByLabel("Price of all variants: Tričko Henley");
  await expect(henley).toHaveValue("499.90");
  sql(
    `UPDATE variant_prices SET compare_at_minor = 70000 WHERE ${ofList} AND amount_minor = 49990`,
  );
  await henley.fill("480");
  await page.getByRole("button", { name: "Save prices" }).click();
  await expect(page.getByText("Prices saved").first()).toBeVisible();
  await expect(bar()).toHaveCount(0);
  expect(
    sql(
      `SELECT DISTINCT compare_at_minor FROM variant_prices WHERE ${ofList} AND amount_minor = 48000`,
    ),
  ).toBe("70000");
  await page.reload();
  await henley.fill("700");
  await expect(row("Tričko Henley")).toContainText("Must be below the compare-at price");
  await expect(page.getByRole("button", { name: "Save prices" })).toBeDisabled();
  await page.getByRole("button", { name: "Discard" }).click();
  sql(`UPDATE variant_prices SET compare_at_minor = NULL, amount_minor = 49990
       WHERE ${ofList} AND amount_minor = 48000`);
  await page.reload();
});

test("a retyped equal amount is forgotten and never overwrites a colleague's change", async () => {
  const ofList = `price_list_id = (SELECT id FROM price_lists WHERE name = '${list}')`;
  const henley = page.getByLabel("Price of all variants: Tričko Henley");
  await expect(henley).toHaveValue("499.90");
  await henley.fill("499,9");
  await henley.blur();
  sql(`UPDATE variant_prices SET amount_minor = 45000 WHERE ${ofList} AND amount_minor = 49990`);
  await search().fill("Ledvinka");
  await expect(row("Ledvinka").first()).toBeVisible();
  await search().fill("Tričko Henley");
  await expect(henley).toHaveValue("450.00");
  await expect(bar()).toHaveCount(0);
  sql(`UPDATE variant_prices SET amount_minor = 49990 WHERE ${ofList} AND amount_minor = 45000`);
  await page.reload();
});

test("a price typed while another one for the same field is being saved stays", async () => {
  const henley = page.getByLabel("Price of all variants: Tričko Henley");
  await expect(henley).toHaveValue("499.90");
  let answer = () => {};
  const held = new Promise<void>((resolve) => {
    answer = resolve;
  });
  await page.route("**/admin/v1/price-lists/*/prices", async (route) => {
    if (route.request().method() === "PUT") await held;
    await route.continue();
  });
  await henley.fill("520");
  await page.getByRole("button", { name: "Save prices" }).click();
  await henley.fill("499.90");
  await henley.blur();
  answer();
  await expect(page.getByText("Prices saved")).toBeVisible();
  await expect(bar()).toBeVisible();
  await expect(henley).toHaveValue("499.90");
  await page.unroute("**/admin/v1/price-lists/*/prices");
  await page.getByRole("button", { name: "Save prices" }).click();
  await expect(bar()).toHaveCount(0);
  await expect.poll(prices).toContain("49990|");
  expect(prices()).not.toContain("52000|");
});

test("a typed price stays until it is saved or the field says what is stored", async () => {
  const ofList = `price_list_id = (SELECT id FROM price_lists WHERE name = '${list}')`;
  const store = (from: number, to: number) =>
    sql(
      `UPDATE variant_prices SET amount_minor = ${to} WHERE ${ofList} AND amount_minor = ${from}`,
    );
  const henley = page.getByLabel("Price of all variants: Tričko Henley");
  const awayAndBack = async () => {
    await row("Tričko Henley").getByRole("link", { name: "Tričko Henley" }).click();
    await expect(page.getByRole("heading", { name: "Tričko Henley", level: 1 })).toBeVisible();
    await page.goBack();
  };
  await page.reload();
  await expect(henley).toHaveValue("499.90");
  await henley.fill("520");
  await expect(bar()).toBeVisible();
  store(49_990, 52_000);
  await awayAndBack();
  await expect(bar()).toHaveCount(0);

  store(52_000, 53_000);
  await awayAndBack();
  await expect(henley).toHaveValue("520");
  await expect(bar()).toBeVisible();
  await henley.fill("530");
  await henley.blur();
  await expect(bar()).toHaveCount(0);

  await henley.fill("520");
  store(53_000, 52_000);
  await awayAndBack();
  await expect(bar()).toHaveCount(0);
  await henley.fill("530");
  await page.getByRole("button", { name: "Save prices" }).click();
  await expect(bar()).toHaveCount(0);
  expect(prices()).toContain("53000|");
  store(53_000, 49_990);
  await page.reload();
});

test("a saved price is no draft any more, even when the page is left before the list is fresh", async () => {
  const henley = page.getByLabel("Price of all variants: Tričko Henley");
  await expect(henley).toHaveValue("499.90");
  let answer = () => {};
  const held = new Promise<void>((resolve) => {
    answer = resolve;
  });
  await page.route("**/admin/v1/price-lists/*/prices*", async (route) => {
    if (route.request().method() === "PUT") await held;
    await route.continue();
  });
  await henley.fill("520");
  const saved = page.waitForResponse((r) => r.request().method() === "PUT");
  await page.getByRole("button", { name: "Save prices" }).click();
  await row("Tričko Henley").getByRole("link", { name: "Tričko Henley" }).click();
  await expect(page.getByRole("heading", { name: "Tričko Henley", level: 1 })).toBeVisible();
  answer();
  await saved;
  await page.unroute("**/admin/v1/price-lists/*/prices*");
  const ofList = `price_list_id = (SELECT id FROM price_lists WHERE name = '${list}')`;
  sql(`UPDATE variant_prices SET amount_minor = 53000 WHERE ${ofList} AND amount_minor = 52000`);
  await page.goBack();
  await expect(henley).toHaveValue("530.00");
  await expect(bar()).toHaveCount(0);
  sql(`UPDATE variant_prices SET amount_minor = 49990 WHERE ${ofList} AND amount_minor = 53000`);
  await page.reload();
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
    .getByRole("button", { name: /^Show variants/ })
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

test("the settings of a price list show its code", async () => {
  await page.getByRole("button", { name: "Name and markets" }).click();
  const dialog = page.getByRole("dialog", { name: list });
  const code = dialog.getByRole("textbox", { name: "Code", exact: true });
  await expect(code).toHaveValue(list.toLowerCase().replace(" ", "-"));
  await expect(code).not.toBeEditable();
  await expect(dialog).toContainText("For imports and integrations");
  await dialog.getByRole("button", { name: "Cancel" }).click();
});

test("a sale names what it applies to and when it ends", async () => {
  const name = `Výprodej ${run}`;
  await page.goto("/sales");
  await page.getByRole("button", { name: "New sale" }).first().click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name").fill(name);
  await dialog.getByLabel("Discount (%)").fill("5");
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

test("coupons are found by code and by what they do now, and leave as a table", async () => {
  const [old, running] = [`STARY${run}`, `BEZI${run}`].map((code) => code.toUpperCase());
  sql(`INSERT INTO coupons (tenant_id, code, kind, value, ends_at, published) VALUES
         (${demo}, '${old}', 'percent', 1000, now() - interval '1 day', false),
         (${demo}, '${running}', 'free_shipping', NULL, NULL, false)`);
  await page.goto("/coupons");
  await page.getByRole("searchbox", { name: "Search by code" }).fill(run);
  await expect(row(old ?? "")).toBeVisible();
  await expect(row(running ?? "")).toBeVisible();
  await page.getByRole("button", { name: "Add filter" }).click();
  const panel = page.getByRole("dialog", { name: "Filter the list" });
  await panel.getByRole("tab", { name: "Status" }).click();
  await panel.getByText("Ended", { exact: true }).click();
  await panel.getByRole("button", { name: "Done" }).click();
  await expect(row(running ?? "")).toHaveCount(0);
  await expect(page).toHaveURL(/state=ended/);
  await expectAccessible(page, "filtered coupons");
  const download = page.waitForEvent("download");
  await page.getByRole("button", { name: "Export 1 row" }).click();
  const csv = await readFile(await (await download).path(), "utf8");
  expect(csv).toContain(`${old};Ended;Percentage;10;`);

  await page.goto("/coupons");
  await page.getByRole("searchbox", { name: "Search by code" }).fill(`nothing-${run}`);
  await expect(page.getByText("No coupon matches the filter")).toBeVisible();
  await page.getByRole("button", { name: "Clear filters" }).click();
  await expect(page).toHaveURL("/coupons");
  sql(`DELETE FROM coupons WHERE code IN ('${old}', '${running}')`);
});

test("a coupon says how often it was used and when it ends", async () => {
  const code = `POUZITY${run}`.toUpperCase();
  sql(`INSERT INTO coupons (tenant_id, code, kind, value, usage_limit, used_count, ends_at, published)
       VALUES (${demo}, '${code}', 'percent', 1000, NULL, 12, now() + interval '3 days', false)`);
  await page.goto("/coupons");
  await expect(row(code)).toContainText("Used 12 times");
  await expect(row(code)).toContainText("Active");
  await expect(row(code)).toContainText(/Ends in 3 days, \w{3} \d+, \d{4}/);
  await row(code).getByRole("button", { name: code, exact: true }).click();
  const dialog = page.getByRole("dialog", { name: code });
  await dialog.getByText("Conditions and limits").click();
  await dialog.getByLabel("Uses in total").fill("12");
  await expect(dialog).toContainText("before this coupon and without shipping");
  await expectAccessible(page, "coupon dialog");
  await dialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(row(code)).toContainText("Used 12 of 12 times");
  await expect(row(code)).toContainText("Used up");
  await expect(row(code)).not.toContainText("Ends");
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await row(code)
    .getByRole("button", { name: `Copy ${code}` })
    .click();
  await expect(page.getByText("Copied", { exact: true })).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(code);
  sql(`DELETE FROM coupons WHERE code = '${code}'`);
});

test("a running sale says why parts of it are locked, and all it applies to", async () => {
  const name = `Běžící ${run}`;
  sql(`INSERT INTO sales (tenant_id, name, kind, value, starts_at, ends_at, targets)
       SELECT ${demo}, '${name}', 'percent', 1000, now() - interval '1 day', now() + interval '1 hour',
         jsonb_build_object('product_ids', (SELECT jsonb_agg(id) FROM
           (SELECT id FROM products WHERE tenant_id = ${demo} ORDER BY id LIMIT 5) p))`);
  await page.goto("/sales");
  await row(name).getByRole("button", { name: "and 2 more" }).click();
  await expect(row(name).getByRole("button", { name: "Show less" })).toBeVisible();
  await row(name).getByRole("button", { name, exact: true }).click();
  const dialog = page.getByRole("dialog", { name });
  await expect(dialog).toContainText("its discount and start cannot change");
  await expect(dialog.getByLabel("Starts")).toBeDisabled();
  await page.setViewportSize({ width: 390, height: 844 });
  const save = dialog.getByRole("button", { name: "Save", exact: true });
  await expect(save).toBeInViewport();
  const covered: string[] = [];
  await dialog.getByLabel("Name").focus();
  do {
    await page.keyboard.press("Tab");
    const hidden = await dialog.evaluate((root) => {
      const field = document.activeElement;
      const drawn = field && field.clientHeight < 4 ? field.parentElement : field;
      if (!field || !drawn) return "nothing is focused";
      const { left, width, top, bottom } = drawn.getBoundingClientRect();
      const seen = [top + 1, bottom - 1].every((y) => {
        const hit = document.elementFromPoint(left + width / 2, y);
        return hit !== null && root.contains(hit) && (drawn.contains(hit) || hit.contains(drawn));
      });
      return seen ? "" : field.outerHTML.slice(0, 120);
    });
    if (hidden) covered.push(hidden);
  } while (!(await save.evaluate((el) => el === document.activeElement)));
  expect(covered).toEqual([]);
  await page.setViewportSize({ width: 1280, height: 860 });
  await dialog.getByRole("button", { name: "Cancel" }).click();
  sql(`DELETE FROM sales WHERE name = '${name}'`);
});

test("sales that meet on a product say so, with their dates and the price that applies", async () => {
  const sale = (id: string, name: string, basis_points: number) => ({
    ...{ id, name, discount: { type: "percent", basis_points }, targets: { all: true } },
    ...{ starts_at: "2026-12-01T12:00:00Z", ends_at: null },
    ...{ created_at: "2026-12-01T00:00:00Z", updated_at: "2026-12-01T00:00:00Z" },
  });
  const items = [
    sale("s1", "Winter", 2000),
    sale("s2", "Sweatshirts", 500),
    sale("s3", "Spring", 500),
  ];
  const [winter, sweatshirts] = items;
  await page.route("**/admin/v1/sales?*", (route) =>
    route.fulfill({
      json: {
        ...{ items, product_names: {}, next_cursor: null },
        overlaps: { s1: [sweatshirts], s2: [winter] },
      },
    }),
  );
  await page.goto("/sales");
  const cheaper = row("Overlaps with Sweatshirts");
  await expect(cheaper).toContainText(
    "Overlaps with Sweatshirts (Dec 1, 2026 – …). On products in both, shoppers pay the lowest price.",
  );
  await expect(row("Overlaps with Winter")).toContainText("shoppers pay the lowest price.");
  await expect(row("Spring")).not.toContainText("Overlaps");
  await expectAccessible(page, "overlapping sales");
  await cheaper.getByRole("button", { name: "Sweatshirts" }).click();
  await expect(page.getByRole("dialog", { name: "Sweatshirts" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.unroute("**/admin/v1/sales?*");
});

test("a price for all variants is confirmed when some of them had it before", async () => {
  const ofList = `(SELECT id FROM price_lists WHERE name = '${list}')`;
  await page.goto("/price-lists");
  await page.getByRole("link", { name: list }).click();
  await search().fill("Henley");
  const henley = page.getByLabel("Price of all variants: Tričko Henley");
  await expect(henley).toHaveValue("499.90");
  sql(`UPDATE variant_prices SET amount_minor = 52000 WHERE variant_id = (
         SELECT p.variant_id FROM variant_prices p WHERE p.price_list_id = ${ofList}
           AND p.amount_minor = 49990 ORDER BY 1 LIMIT 1) AND price_list_id = ${ofList}`);
  await page.reload();
  await search().fill("Henley");
  await expect(henley).toHaveAttribute("placeholder", "Differs");
  await henley.fill("520");
  await expect(row("Tričko Henley")).toContainText(/Changes all \d+ variants/);
  await page.getByRole("button", { name: "Save prices" }).click();
  await expect(row("Tričko Henley")).toContainText(/Saved for all \d+ variants/);
});
