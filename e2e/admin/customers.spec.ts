import { readFile } from "node:fs/promises";
import { expect, type Page, test } from "@playwright/test";
import { assistant, expectAccessible, run, signInOwner, sql, tooWide } from "./support.ts";

const demo = "(SELECT id FROM platform.tenants WHERE slug = 'demo')";
const name = `Alžběta Věrná ${run}`;
const email = `alzbeta-${run}@example.test`;

let page: Page;
let id = "";
let numbers: string[] = [];

test.beforeAll(async ({ browser }) => {
  id =
    sql(`INSERT INTO customers (tenant_id, email, locale) VALUES (${demo}, '${email}', 'cs')
         RETURNING id`).split("\n")[0] ?? "";
  numbers =
    sql(`UPDATE orders SET customer_id = '${id}', email = '${email}', phone = '+420 601 222 333'
    WHERE id IN (SELECT o.id FROM orders o WHERE o.tenant_id = ${demo} AND o.currency = 'CZK'
                   AND o.customer_id IS NULL AND o.email LIKE '%@history.example.com'
                   AND NOT EXISTS (SELECT FROM payment_attempts a WHERE a.order_id = o.id)
                 ORDER BY o.id DESC LIMIT 2 FOR UPDATE SKIP LOCKED)
    RETURNING number`)
      .split("\n")
      .filter((line) => /^\d+$/.test(line));
  sql(`INSERT INTO order_addresses (tenant_id, order_id, kind, name, street, city, postal_code, country)
       SELECT tenant_id, id, 'billing', '${name}', 'Lipová 7', 'Brno', '602 00', 'CZ'
       FROM orders WHERE customer_id = '${id}'
       ON CONFLICT (tenant_id, order_id, kind) DO UPDATE SET name = EXCLUDED.name`);
  sql(`WITH paid AS (
         INSERT INTO payment_attempts (tenant_id, order_id, method, status, amount_minor, currency)
         SELECT tenant_id, id, 'fake', 'succeeded', 123450, 'CZK' FROM orders
         WHERE customer_id = '${id}' AND number = ${numbers[0]}
         RETURNING id, tenant_id, order_id)
       INSERT INTO refunds (tenant_id, order_id, attempt_id, amount_minor, currency, status, created_by)
       SELECT tenant_id, order_id, id, 23450, 'CZK', 'succeeded', 'e2e' FROM paid`);
  page = await signInOwner(browser);
  await expect(page.getByRole("heading", { name: "Home", level: 1 })).toBeVisible();
});

test.afterAll(async () => {
  await page.context().close();
});

const main = () => page.getByRole("main");
const paid = /CZK\s1,000\.00/;

test("the list names the customer and what they spent, and opens their page", async () => {
  await page.goto("/customers");
  await page.getByRole("searchbox", { name: "Search by name or email" }).fill(name);
  await expect(
    main()
      .getByRole("status")
      .filter({ hasText: /\b1 customer\b/ }),
  ).toBeVisible();
  const row = main().locator("tbody tr");
  await expect(row).toContainText(email);
  await expect(row.getByRole("cell", { name: "2", exact: true })).toBeVisible();
  await expect(row).toContainText(paid);
  await expectAccessible(page, "customers");
  await row.click();
  await expect(page).toHaveURL(`/customers/${id}`);
});

test("customers are narrowed down by what they bought, and leave as a table", async () => {
  await page.goto(`/customers?q=${encodeURIComponent(email)}`);
  await expect(main().locator("tbody tr")).toHaveCount(1);
  const open = async (tab: string) => {
    await page.getByRole("button", { name: "Add filter" }).click();
    const panel = page.getByRole("dialog", { name: "Filter the list" });
    await panel.getByRole("tab", { name: tab }).click();
    return panel;
  };
  const spent = await open("Total spent");
  await spent.getByLabel("Currency").selectOption("CZK");
  await spent.getByLabel("From").fill("1000,01");
  await spent.getByRole("button", { name: "Apply" }).click();
  await expect(main().getByText("Nobody found")).toBeVisible();
  await spent.getByLabel("From").fill("1000");
  await spent.getByRole("button", { name: "Apply" }).click();
  await spent.getByRole("button", { name: "Done" }).click();
  await expect(page).toHaveURL(/currency=CZK/);
  await expect(main().locator("tbody tr")).toHaveCount(1);
  await expect(main().getByRole("list", { name: "Filter the list" })).toContainText("Total spent");
  await expectAccessible(page, "filtered customers");

  const download = page.waitForEvent("download");
  await main().getByRole("button", { name: "Export 1 row" }).click();
  const file = await download;
  expect(file.suggestedFilename()).toMatch(/^customers-\d{4}-\d{2}-\d{2}\.csv$/);
  const csv = await readFile(await file.path(), "utf8");
  expect(csv).toContain("Name;Email;Phone;Language;Customer since;Number of orders");
  expect(csv).toContain(`${name};${email};`);
  expect(csv).toContain(";2;");
  expect(csv).toContain(";1000,00;CZK;");

  const bought = await open("Purchases");
  await bought.getByText("Have never ordered").click();
  await expect(main().getByText("Nobody found")).toBeVisible();
  await bought.getByRole("button", { name: "Done" }).click();
  await main().getByRole("button", { name: "Clear filters" }).click();
  await expect(page).toHaveURL("/customers");

  const search = page.getByRole("searchbox", { name: "Search by name or email" });
  await search.fill(`nobody-${run}`);
  await expect(main().getByText("Nobody found")).toBeVisible();
  await expect(main().getByRole("button", { name: "Save view" })).toHaveCount(0);
  await main().getByRole("button", { name: "Clear filters" }).click();
  await expect(page).toHaveURL("/customers");
  await expect(search).toHaveValue("");
});

test("the page says who it is, how to reach them, what they spent and ordered", async () => {
  await page.goto(`/customers/${id}`);
  await expect(page.getByRole("heading", { name, level: 1 })).toBeVisible();
  await expect(main().getByRole("definition").filter({ hasText: paid })).toBeVisible();
  await expect(main().getByRole("link", { name: "Write an email" })).toHaveAttribute(
    "href",
    `mailto:${email}`,
  );
  await expect(main().getByRole("link", { name: "+420 601 222 333" })).toBeVisible();
  await expect(main().getByText("Not subscribed")).toBeVisible();
  await expect(main().getByText("Not allowed")).toBeVisible();
  await expect(main()).toContainText("Lipová 7");
  await expect(main()).toContainText("From the last order");
  await expectAccessible(page, "customer");

  const orders = main().getByRole("table", { name: "Orders" });
  await expect(orders.locator("tbody tr")).toHaveCount(2);
  await orders.getByRole("link", { name: numbers[0], exact: true }).click();
  await expect(page.getByRole("heading", { name: `Order ${numbers[0]}`, level: 1 })).toBeVisible();
  await main().getByRole("link", { name, exact: true }).click();
  await expect(page).toHaveURL(`/customers/${id}`);
});

test("on a phone the email and phone stand right under the name", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`/customers/${id}`);
  const header = main().locator("header");
  await expect(header.getByRole("link", { name: email })).toBeVisible();
  await expect(header.getByRole("link", { name: "+420 601 222 333" })).toBeInViewport();
  await expect(main().getByRole("link", { name: email })).toHaveCount(1);
  await page.setViewportSize({ width: 1280, height: 860 });
});

test("on a phone an order with a late refund fits and says so", async () => {
  await page.route("**/admin/v1/orders?*", async (route) => {
    const response = await route.fetch();
    const list: { items: Record<string, unknown>[] } = await response.json();
    for (const order of list.items) {
      order.payment_status = "paid";
      order.open_return = true;
      order.return_due_at = new Date(Date.now() - 2 * 86_400_000).toISOString();
    }
    await route.fulfill({ response, json: list });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`/customers/${id}`);
  const orders = main().getByRole("table", { name: "Orders" });
  await expect(orders.locator("tbody tr").first()).toContainText("Refund 2 days overdue");
  expect(await tooWide(page)).toEqual([]);
  await expectAccessible(page, "customer with a late refund on a phone");
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.unrouteAll();
});

test("the assistant is not told whose page is open", async () => {
  await page.goto(`/customers/${id}`);
  await expect(page.getByRole("heading", { name, level: 1 })).toBeVisible();
  await page.getByRole("button", { name: "Assistant", exact: true }).click();
  await expect(assistant(page)).toBeVisible();
  const asked = page.waitForRequest((r) => r.method() === "POST" && r.url().includes("/ai/"));
  await assistant(page).getByRole("textbox").fill("What can I do here?");
  await assistant(page).getByRole("textbox").press("Enter");
  const body = (await asked).postData() ?? "";
  expect(body).toContain("customers");
  for (const secret of [name, email, id]) expect(body).not.toContain(secret);
  await expect(assistant(page)).not.toContainText(email);
});

test("a customer who does not exist is an error, not an empty page", async () => {
  await page.goto("/customers/00000000-0000-7000-8000-000000000000");
  await expect(main().getByRole("alert")).toBeVisible();
});

const PAGES = [
  "/customers",
  "/marketing/segments",
  "/marketing/subscribers",
  "/marketing/campaigns",
  "/marketing/campaigns/new",
  "/marketing/flows",
  "/marketing/reviews",
  "/sales",
  "/coupons",
  "/price-lists",
];

for (const { where, width, height } of [
  { where: "a phone", width: 390, height: 844 },
  { where: "a window with the assistant open", width: 1440, height: 900 },
])
  test(`customers, marketing and discounts fit ${where}`, async () => {
    test.setTimeout(90_000);
    const list = sql(`SELECT id FROM price_lists WHERE tenant_id = ${demo} LIMIT 1`);
    const wide = await (await page.context().browser())?.newContext({
      storageState: await page.context().storageState(),
      viewport: { width, height },
    });
    if (!wide) throw new Error("no browser");
    const tab = await wide.newPage();
    await tab.addInitScript(() => localStorage.setItem("admin.locale", "cs"));
    for (const url of [...PAGES, `/customers/${id}`, `/price-lists/${list}`]) {
      await tab.goto(url);
      await tab.waitForLoadState("networkidle");
      if (width > 390) {
        await tab.getByRole("button", { name: "Asistent", exact: true }).click();
        await expect(tab.getByRole("region", { name: "Asistent", exact: true })).toBeVisible();
      }
      expect(await tooWide(tab), url).toEqual([]);
      expect(await tab.evaluate(() => document.documentElement.scrollWidth), url).toBe(width);
    }
    await wide.close();
  });
