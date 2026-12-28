import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, openPage, run, signInOwner, sql } from "./support.ts";

const customer = { name: `Žofie Hledaná ${run}`, email: `zofie-${run}@example.test` };
const newcomer = `bez-objednavky-${run}@example.test`;

let page: Page;
let order: { number: string; email: string };

test.beforeAll(async ({ browser }) => {
  sql(`INSERT INTO customers (tenant_id, email, name, locale)
       SELECT t.id, c.email, c.name, 'cs' FROM platform.tenants t,
         (VALUES ('${customer.email}', '${customer.name}'), ('${newcomer}', NULL)) AS c (email, name)
       WHERE t.slug = 'demo'`);
  const [number = "", email = ""] = sql(`SELECT o.number, o.email FROM orders o
    JOIN platform.tenants t ON t.id = o.tenant_id AND t.slug = 'demo'
    WHERE o.email LIKE '%@history.example.com' ORDER BY o.id LIMIT 1`).split("|");
  order = { number, email };
  sql(`UPDATE orders o SET customer_id = c.id FROM customers c
       WHERE c.email = '${customer.email}' AND o.tenant_id = c.tenant_id
         AND o.number = ${order.number}`);
  page = await signInOwner(browser);
  await expect(page.getByRole("navigation", { name: "Main navigation" })).toBeVisible();
});

test.afterAll(async () => {
  await page.context().close();
});

const dialog = () => page.getByRole("dialog", { name: "Search" });
const openSearch = () =>
  page.getByRole("button", { name: "Find an order, product or customer", exact: true });
const field = () => dialog().getByRole("combobox", { name: "Search" });
const group = (name: string) => dialog().getByRole("group", { name });
const selected = () => dialog().getByRole("option", { selected: true });

async function search(text: string): Promise<void> {
  await expect(page.getByRole("main")).toBeVisible();
  await page.keyboard.press("Control+k");
  await expect(field()).toBeFocused();
  await field().fill(text);
}

test("a page opens by its name in another language, by keyboard", async () => {
  await page.goto("/products");
  await search("dane");
  await expect(selected()).toHaveText(/^Tax/);
  await expectAccessible(page, "search results");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL("/settings/tax");
  await expect(dialog()).toHaveCount(0);
  await expect(page.getByRole("main")).toBeFocused();
});

test("an order opens by its number and a customer opens their page", async () => {
  await search(order.number);
  await expect(group("Orders").getByRole("option")).toContainText([order.email]);
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: order.number, level: 1 })).toBeVisible();

  await search(customer.email);
  await expect(group("Customers").getByRole("option")).toHaveText([
    `${customer.name}${customer.email}`,
  ]);
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/customers\/[0-9a-f-]{36}$/);
  await expect(page.getByRole("heading", { name: customer.name, level: 1 })).toBeVisible();
  await expect(page.getByRole("table", { name: "Orders" }).locator("tbody tr")).toHaveCount(1);
});

test("a customer without orders opens their page, and the list keeps no old search", async () => {
  await page.goto("/customers");
  const rows = page.getByRole("main").locator("tbody tr");
  const box = page.getByRole("searchbox", { name: "Search by name or email" });
  await box.fill("nobody-has-this");
  await expect(page.getByText("Nobody found")).toBeVisible();
  await search(newcomer);
  await expect(group("Customers").getByRole("option")).toHaveText([newcomer]);
  await page.keyboard.press("Enter");
  await expect(dialog()).toHaveCount(0);
  await expect(page.getByRole("heading", { name: newcomer, level: 1 })).toBeVisible();
  await expect(page.getByText("No order yet")).toBeVisible();

  await openPage(page, "Customers");
  await expect(box).toHaveValue("");
  await expect(rows.filter({ hasText: customer.email })).toHaveCount(1);
});

test("the same search asks again, so a deleted product is gone", async () => {
  await search("mikina");
  await expect(group("Products").getByRole("option").first()).toBeVisible();
  await page.keyboard.press("Escape");
  let answer = () => {};
  const held = new Promise<void>((resolve) => {
    answer = resolve;
  });
  await page.route("**/admin/v1/products?*", async (route) => {
    await held;
    await route.fulfill({ json: { items: [], next_cursor: null } });
  });
  const asked = page.waitForRequest(/products\?.*q=mikina/);
  await search("mikina");
  await asked;
  await expect(group("Products")).toHaveCount(0);
  answer();
  await expect(dialog().getByText("Searching")).toHaveCount(0);
  await expect(group("Products")).toHaveCount(0);
  await page.unroute("**/admin/v1/products?*");
  await page.keyboard.press("Escape");
});

test("arrow keys walk through all groups, five results at most in each", async () => {
  await search("tri");
  const products = group("Products").getByRole("option");
  await expect(products).toHaveCount(5);
  const options = dialog().getByRole("option");
  const first = await options.first().textContent();
  const last = await options.last().textContent();
  await expect(selected()).toHaveText(first ?? "");
  await page.keyboard.press("ArrowUp");
  await expect(selected()).toHaveText(last ?? "");
  await expect(field()).toHaveAttribute(
    "aria-activedescendant",
    (await selected().getAttribute("id")) ?? "",
  );
  await page.keyboard.press("ArrowDown");
  await expect(selected()).toHaveText(first ?? "");
  await page.keyboard.press("Escape");

  await search("customers");
  await expect(dialog().getByRole("group").first()).toHaveAccessibleName("Pages");
  await expect(selected()).toHaveText(/^Customers/);
  await page.keyboard.press("Escape");
});

test("a product opened from another product starts clean", async () => {
  const name = page.getByRole("textbox", { name: "Name" }).first();
  const open = async (product: string) => {
    await search(product);
    await expect(group("Products").getByRole("option")).toHaveCount(1);
    await page.keyboard.press("Enter");
    await expect(name).toHaveValue(product);
  };
  await open("Mikina Polozip");
  await open("Mikina Vafle");
  await page.route("**/admin/v1/products/*", (route) =>
    route.request().method() === "PUT"
      ? route.fulfill({ status: 500, body: "" })
      : route.fallback(),
  );
  await page.getByRole("button", { name: "Save product" }).click();
  await expect(page.locator("#save-error")).toBeVisible();
  await open("Mikina Polozip");
  await expect(page.locator("#save-error")).toHaveCount(0);
  await page.unroute("**/admin/v1/products/*");
});

test("Escape gives the focus back and leaves the form as it was", async () => {
  await page.goto("/customers");
  const box = page.getByRole("searchbox", { name: "Search by name or email" });
  await box.fill("kk");
  await search("nothing-like-this");
  await expect(dialog().getByRole("status")).toHaveText("Nothing found.");
  await page.keyboard.press("Control+k");
  await page.keyboard.press("Escape");
  await expect(dialog()).toHaveCount(0);
  await expect(box).toBeFocused();
  await expect(box).toHaveValue("kk");

  const button = openSearch();
  await button.click();
  await expect(field()).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(button).toBeFocused();
  await page.getByRole("link", { name: "Settings", exact: true }).click();
  await expect(button).toBeVisible();
});

test("one failing source does not hide the others", async () => {
  await page.goto("/");
  await page.route("**/admin/v1/orders?*", (route) =>
    route.fulfill({ status: 500, contentType: "application/problem+json", body: "{}" }),
  );
  await search("mikina");
  await expect(group("Products").getByRole("option").first()).toBeVisible();
  await expect(dialog().getByRole("status")).toHaveText("Orders: the search failed.");
  await expectAccessible(page, "search with a failed source");
  await page.unroute("**/admin/v1/orders?*");
  await page.keyboard.press("Escape");
});

test("a late answer to an older text is not shown", async () => {
  await page.route("**/admin/v1/products?*", async (route) => {
    if (route.request().url().includes("q=polozip")) await new Promise((r) => setTimeout(r, 1500));
    await route.continue().catch(() => undefined);
  });
  const slow = page.waitForRequest(/products\?.*q=polozip/);
  await search("polozip");
  await slow;
  await field().fill("mikina vafle");
  await expect(group("Products").getByRole("option")).toHaveText([/^Mikina Vafle/]);
  await page.waitForTimeout(1600);
  await expect(group("Products").getByRole("option")).toHaveText([/^Mikina Vafle/]);
  await page.unroute("**/admin/v1/products?*");
  await page.keyboard.press("Escape");
});

test("the order list is searched by number or email and keeps the text in the address", async () => {
  await page.goto("/orders");
  const box = page.getByRole("searchbox", { name: "Search by order number, email or name" });
  const rows = page.getByRole("main").locator("tbody tr");
  await box.fill(order.number);
  await expect(page).toHaveURL(`/orders?q=${order.number}`);
  await expect(rows).toHaveCount(1);
  await expect(rows).toContainText(order.email);
  await expectAccessible(page, "order search");
  await rows.getByRole("link").click();
  await expect(page.getByRole("heading", { name: order.number, level: 1 })).toBeVisible();
  await page.goBack();
  await expect(box).toHaveValue(order.number);
  await expect(rows).toHaveCount(1);

  await page.getByRole("button", { name: "Add filter" }).click();
  const panel = page.getByRole("dialog", { name: "Filter orders" });
  await panel.getByRole("tab", { name: "Order status" }).click();
  await panel.getByRole("checkbox", { name: "Cancelled" }).focus();
  await page.keyboard.press("Space");
  await page.keyboard.press("Escape");
  await expect(page.getByText("No orders found")).toBeVisible();
  await search(customer.email);
  await expect(group("Customers").getByRole("option")).toHaveCount(1);
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/customers\/[^?]+$/);
  await openPage(page, "Orders");
  await expect(box).toHaveValue("");
  await expect(page.getByRole("list", { name: "Filter orders" })).toHaveCount(0);
});

test("the last row asks the assistant, and only when it is chosen", async () => {
  await page.goto("/orders");
  const chat = page.getByRole("region", { name: "Assistant" });
  await search("Which orders should I ship");
  await expect(dialog().getByRole("status")).toHaveText("Nothing found.");
  const row = dialog().getByRole("option");
  await expect(row).toHaveText("Ask the assistant: Which orders should I ship");
  await page.keyboard.press("Enter");
  await expect(dialog()).toBeVisible();
  await expect(chat).toHaveCount(0);
  await page.keyboard.press("ArrowDown");
  await expect(row).toHaveAttribute("aria-selected", "true");
  await expectAccessible(page, "search with the assistant row");
  await page.keyboard.press("Enter");
  await expect(dialog()).toHaveCount(0);
  const log = chat.getByRole("region", { name: "Conversation" });
  await expect(log.getByText("Which orders should I ship")).toBeVisible();
  await expect(log.getByText(/^Orders to ship/)).toBeVisible({ timeout: 30_000 });
  await expect(chat.getByRole("textbox", { name: "Message" })).toBeFocused();
  await chat.getByRole("button", { name: "Close assistant" }).click();
});

test("on a phone the search is in the top bar", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/");
  const button = openSearch();
  await button.click();
  await expect(field()).toBeFocused();
  await expect(page.getByRole("dialog")).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(button).toBeFocused();

  await button.click();
  await field().fill("mikina");
  await expect(group("Products").getByRole("option")).toHaveCount(5);
  await expectAccessible(page, "phone search");
  const width = await page.evaluate(() => document.documentElement.scrollWidth);
  expect(width).toBeLessThanOrEqual(390);
  await group("Products").getByRole("option").first().click();
  await expect(page).toHaveURL(/\/products\/[0-9a-f-]+$/);
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await button.click();
  await dialog().getByRole("button", { name: "Close" }).click();
  await expect(dialog()).toHaveCount(0);
  await button.click();
  await expect(field()).toBeFocused();
  await page.goBack();
  await expect(page).toHaveURL("/");
  await expect(dialog()).toHaveCount(0);

  await button.click();
  await field().fill("How are sales");
  await dialog()
    .getByRole("option", { name: /^Ask the assistant/ })
    .click();
  const chat = page.getByRole("dialog", { name: "Assistant" });
  await expect(chat.getByText("How are sales")).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(1);
  await chat.getByRole("button", { name: "Close assistant" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await page.getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(1);
});
