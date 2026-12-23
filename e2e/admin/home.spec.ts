import { expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  createTenant,
  expectAccessible,
  magicLink,
  openPage,
  run,
  signInOwner,
  sql,
  useEnglish,
} from "./support.ts";

const TODO = "**/admin/v1/todo";
const REPORT = "**/admin/v1/analytics/dashboard*";
const reviewer = `Home ${run}`;
const declaration = `home-${run}`;

let page: Page;
let flagged = "";

test.beforeAll(async ({ browser }) => {
  const ofDemo = "tenant_id = (SELECT id FROM platform.tenants WHERE slug = 'demo')";
  const [returned = "", late = ""] = sql(
    `SELECT id FROM orders WHERE ${ofDemo} AND email LIKE '%@history.example.com'
       AND status = 'delivered' AND exception IS NULL ORDER BY id DESC LIMIT 2`,
  ).split("\n");
  flagged = late;
  sql(`UPDATE orders SET exception = 'duplicate_payment' WHERE id = '${flagged}'`);
  sql(`INSERT INTO withdrawals (tenant_id, order_id, email, locale, channel, declaration,
                                refund_due_at)
       SELECT tenant_id, id, email, 'cs', 'web', '${declaration}', '2026-01-05T12:00:00Z'
       FROM orders WHERE id = '${returned}'`);
  sql(`INSERT INTO reviews (tenant_id, product_id, customer_name, rating, body, verified, locale)
       SELECT tenant_id, id, '${reviewer}', 5, 'Hezké', true, 'cs'
       FROM products WHERE ${ofDemo} ORDER BY id LIMIT 1`);
  page = await signInOwner(browser);
  await expect(page.getByRole("heading", { name: "Home", level: 1 })).toBeVisible();
});

test.afterAll(async () => {
  sql(`DELETE FROM reviews WHERE customer_name = '${reviewer}'`);
  sql(`DELETE FROM withdrawals WHERE declaration = '${declaration}'`);
  sql(`UPDATE orders SET exception = NULL WHERE id = '${flagged}'`);
  await page.context().close();
});

test.afterEach(async () => {
  await page.unrouteAll();
});

const todo = (p = page) => p.getByRole("region", { name: "To do" });
const numbers = (p = page) => p.getByRole("region", { name: "Last 30 days" });
const row = (text: RegExp) => todo().getByRole("link", { name: text });

const waiting = {
  orders_to_ship: 7,
  oldest_order_at: "2026-12-18T09:00:00Z",
  payment_exceptions: 1,
  withdrawals: 1,
  next_refund_due_at: "2026-12-28T09:00:00Z",
  reviews: 2,
  oldest_review_at: "2026-12-19T09:00:00Z",
  new_shop: false,
};
const answer = (body: Partial<typeof waiting>) => (p: Page) =>
  p.route(TODO, (route) => route.fulfill({ json: { ...waiting, ...body } }));

async function listed(): Promise<number> {
  const main = page.getByRole("main");
  const rows = main.locator("tbody tr:not(:has(td[colspan])), article");
  await expect(rows.first()).toBeVisible();
  const more = main.getByRole("button", { name: "Load more" });
  while (await more.isVisible()) {
    const before = await rows.count();
    await more.click();
    await expect.poll(() => rows.count()).toBeGreaterThan(before);
  }
  return rows.count();
}

for (const { text, url } of [
  { text: /orders? to ship/, url: "/orders?to_ship=true" },
  { text: /payment exceptions?/, url: "/payments/exceptions" },
  { text: /withdrawals? to refund/, url: "/withdrawals" },
  { text: /reviews? to approve/, url: "/marketing/reviews" },
])
  test(`the row for ${url} opens the list with the counted rows`, async () => {
    await expect(async () => {
      await page.goto("/");
      const count = Number.parseInt(await row(text).innerText({ timeout: 5_000 }), 10);
      await row(text).click();
      await expect(page).toHaveURL(url);
      expect(await listed()).toBe(count);
    }).toPass({ timeout: 40_000 });
  });

test("the order list shows and clears the filter Home opened", async () => {
  await page.goto("/orders?to_ship=true");
  const filter = page.getByRole("checkbox", { name: "Only orders to ship" });
  await expect(filter).toBeChecked();
  await expectAccessible(page, "orders to ship");
  await page.locator("label").filter({ hasText: "Only orders to ship" }).click();
  await expect(page).toHaveURL("/orders");
  await expect(page.getByRole("cell", { name: "Delivered" }).first()).toBeVisible();
});

test("the last 30 days show each currency on its own and lead to the report", async () => {
  await page.goto("/");
  await expect(numbers().getByText("Revenue (CZK)")).toBeVisible();
  await expect(numbers().getByText("Orders", { exact: true })).toBeVisible();
  await expectAccessible(page, "home");
  await numbers().getByRole("link", { name: "Full report" }).click();
  await expect(page).toHaveURL("/analytics");
  await expect(page.getByRole("heading", { name: "Reports", level: 1 })).toBeVisible();
});

test("Home asks again when it is opened again", async () => {
  await answer({ orders_to_ship: 1 })(page);
  await page.goto("/");
  await expect(row(/^1 order to ship/)).toBeVisible();
  await openPage(page, "Products");
  await answer({ orders_to_ship: 2 })(page);
  await openPage(page, "Home");
  await expect(row(/^2 orders to ship/)).toBeVisible();
});

test("only what waits is listed, and nothing waiting says so", async () => {
  await answer({ payment_exceptions: 0, reviews: 0 })(page);
  await page.goto("/");
  await expect(todo().getByRole("link")).toHaveText([
    /^7 orders to ship/,
    /^1 withdrawal to refund/,
  ]);
  await answer({ orders_to_ship: 0, payment_exceptions: 0, withdrawals: 0, reviews: 0 })(page);
  await page.goto("/");
  await expect(todo().getByText("Nothing is waiting for you.")).toBeVisible();
  await expect(todo().getByRole("link")).toHaveCount(0);
  await expect(numbers()).toBeVisible();
  await expectAccessible(page, "home, nothing waiting");
});

test("one failing source does not hide the other", async () => {
  for (const [failing, broken, fine] of [
    [TODO, todo(), numbers().getByText("Revenue (CZK)")],
    [REPORT, numbers(), row(/withdrawals? to refund/)],
  ] as const) {
    await page.route(failing, (route) => route.fulfill({ status: 500, json: {} }));
    await page.goto("/");
    await expect(fine).toBeVisible();
    await expect(broken.getByRole("alert")).toContainText("The data could not be loaded.");
    await expect(fine).toBeVisible();
    await expectAccessible(page, "home, a source failed");
    await page.unroute(failing);
    await broken.getByRole("button", { name: "Try again" }).click();
    await expect(broken.getByRole("alert")).toHaveCount(0);
    await expect(broken.getByRole("link").first()).toBeVisible();
  }
});

test("counts read right in Czech, Slovak and English", async () => {
  await page.goto("/");
  for (const [locale, one, few, many] of [
    ["cs", "1 objednávka k odeslání", "3 objednávky k odeslání", "5 objednávek k odeslání"],
    ["sk", "1 objednávka na odoslanie", "3 objednávky na odoslanie", "5 objednávok na odoslanie"],
    ["en", "1 order to ship", "3 orders to ship", "5 orders to ship"],
  ] as const) {
    const ctx = page.context();
    const p = await ctx.newPage();
    await p.addInitScript((l) => localStorage.setItem("admin.locale", l), locale);
    for (const [orders_to_ship, text] of [
      [1, one],
      [3, few],
      [5, many],
    ] as const) {
      await answer({ orders_to_ship })(p);
      await p.goto("/");
      await expect(p.getByRole("link", { name: text })).toBeVisible();
    }
    await p.close();
  }
});

test("on a phone Home fits the screen and works by keyboard", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await answer({})(page);
  await page.goto("/");
  await expect(todo().getByRole("link")).toHaveCount(4);
  await expect(numbers().getByText("Revenue (CZK)")).toBeVisible();
  const overflow = () =>
    page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
  expect(await overflow()).toBe(0);
  await expectAccessible(page, "home on a phone");
  await row(/payment exception/).focus();
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL("/payments/exceptions");
  await page.setViewportSize({ width: 1280, height: 860 });
});

test("a new shop starts with its next steps; staff see only their pages", async ({ browser }) => {
  const owner = `home-owner-${run}@example.test`;
  const clerk = `home-clerk-${run}@example.test`;
  createTenant(`home-${run}`, `Home ${run}`, owner);
  const signIn = async (email: string) => {
    const p = await (await testContext(browser)).newPage();
    await useEnglish(p);
    await p.goto("/login");
    const since = new Date(Date.now() - 1000);
    await p.getByLabel("Email").fill(email);
    await p.getByRole("button", { name: "Email me a sign-in link" }).click();
    await p.goto(await magicLink(email, since));
    await expect(p.getByRole("heading", { name: "Home", level: 1 })).toBeVisible();
    return p;
  };
  const steps = (p: Page) => p.getByRole("region", { name: "Next steps" }).getByRole("link");

  const shop = await signIn(owner);
  await expect(steps(shop)).toHaveCount(4);
  await expect(todo(shop)).toHaveCount(0);
  await expect(numbers(shop).getByText("0", { exact: true })).toBeVisible();
  await expectAccessible(shop, "home of a new shop");
  await steps(shop).filter({ hasText: "Invite your team" }).click();
  await shop.getByRole("button", { name: "Invite member" }).click();
  const dialog = shop.getByRole("dialog");
  await dialog.getByLabel("Email").fill(clerk);
  await dialog.getByLabel("Role").selectOption("staff");
  await dialog.getByRole("button", { name: "Invite member" }).click();
  await expect(shop.getByText(`Invitation sent to ${clerk}`)).toBeVisible();
  await shop.context().close();

  const staff = await signIn(clerk);
  await expect(steps(staff)).toHaveCount(3);
  await expect(steps(staff).filter({ hasText: "Invite your team" })).toHaveCount(0);
  await answer({})(staff);
  await staff.reload();
  await expect(todo(staff).getByRole("link")).toHaveCount(4);
  await staff.context().close();
});
