import { expect, test } from "@playwright/test";
import { expectAccessible, run, sql } from "../admin/support";
import { tabTo } from "../keyboard";
import { rateHeaders } from "../rate-client";
import {
  ACCOUNT,
  addLine,
  type CartModel,
  CZ,
  checkoutOf,
  expectGrantPage,
  FRESH_HTTPS,
  linkToken,
  newPage,
  postForm,
  redirectLocations,
  sameOriginOrder,
  securityContext,
  signInByEmail,
} from "./support";

const email = `znovu-${run}@example.test`;
let order: string;

test.describe.configure({ mode: "serial" });

test.beforeAll(async ({ browser }) => {
  const buyer = await securityContext(browser);
  order = await sameOriginOrder(await buyer.newPage(), email);
  await buyer.close();
  sql(`INSERT INTO order_lines (tenant_id, order_id, position, sku, name, quantity,
         unit_gross_minor, base_minor, discount_minor, total_minor, tax_rate, tax_minor, net_minor)
       SELECT tenant_id, id, 99, 'GONE', 'Zrušená mikina', 2, 1, 1, 0, 1, '21', 0, 1
       FROM orders WHERE id = '${order}'`);
});

test("a signed-in customer fills the cart from an earlier order by keyboard", async ({
  browser,
}) => {
  const page = await newPage(browser);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`${ACCOUNT}/account?next=/account/orders/${order}`);
  await signInByEmail(page, email);
  await page.waitForURL(`${ACCOUNT}/account/orders/${order}`);
  const again = page.getByRole("button", { name: "Objednat znovu" });
  await expect(async () => {
    await page.reload();
    await expect(again).toBeEnabled({ timeout: 2_000 });
  }).toPass({ timeout: 20_000 });
  await expectAccessible(page, "account order");
  const orders = sql(`SELECT count(*) FROM orders WHERE email = '${email}'`);

  await tabTo(page, again);
  await page.keyboard.press("Enter");
  await page.waitForURL(/\/order-again\?token=[0-9a-f]{64}$/);
  expect(new URL(page.url()).origin).toBe(checkoutOf(CZ));
  const link = page.url();
  await expect(page.getByText("Zboží z košíku v obchodě zůstane tam")).toBeVisible();
  await expect(page.getByRole("region", { name: "Přidáme do košíku" })).toContainText("1×");
  const leftOut = page.getByRole("region", { name: "Vynecháme" });
  await expect(leftOut).toContainText("2× Zrušená mikina");
  await expect(leftOut).toContainText("Už se neprodává.");
  await expectAccessible(page, "order again");

  await tabTo(page, page.getByRole("button", { name: "Přidat a přejít k pokladně" }));
  await page.keyboard.press("Enter");
  await page.waitForURL(`${checkoutOf(CZ)}/`);
  await expect(page.getByRole("heading", { name: "Pokladna" })).toBeVisible();
  expect(sql(`SELECT count(*) FROM orders WHERE email = '${email}'`)).toBe(orders);

  await page.goto(link);
  await expect(page.getByRole("alert")).toContainText("Tato stránka už neplatí");
  await page.context().close();
});

test("same-origin: the goods join the shop's cart once", async ({ browser }) => {
  const again = linkToken();
  sql(`INSERT INTO flow_restore_tokens (tenant_id, token_hash, order_id, market_id, expires_at)
    SELECT tenant_id, '\\x${again.hash}'::bytea, id, market_id, now() + interval '30 minutes'
    FROM orders WHERE id = '${order}'`);
  const buyer = await securityContext(browser, { viewport: { width: 390, height: 844 } });
  const page = await buyer.newPage();
  await page.goto(`${FRESH_HTTPS}/`);
  await addLine(page, FRESH_HTTPS, "mikina-crew");
  const redirects = redirectLocations(page);
  const link = `${FRESH_HTTPS}/_p/order-again?token=${again.token}`;
  await page.goto(link);
  await page.waitForURL(`${FRESH_HTTPS}/_p/order-again`);
  const add = page.getByRole("button", { name: "Přidat a přejít k pokladně" });
  await expect(page.getByText("Co už v košíku máte, v něm zůstane.")).toBeVisible();
  await expect(page.getByRole("region", { name: "Vynecháme" })).toContainText("Už se neprodává.");
  await expectGrantPage(page, again.token, redirects, add, "same-origin order again");

  await page.goto(`${FRESH_HTTPS}/_p/order-again?token=${linkToken().token}`);
  await page.waitForURL(`${FRESH_HTTPS}/_p/order-again?link=invalid`);
  await expect(page.getByRole("alert")).toContainText("Tato stránka už neplatí");
  await expect(add, "a dead link does not offer the order opened before").toHaveCount(0);
  await page.goto(`${FRESH_HTTPS}/_p/order-again`);

  expect(await postForm(page, "/_p/order-again", () => add.dblclick())).toBe("/checkout");
  await expect(page.getByRole("heading", { name: "Pokladna" })).toBeVisible();
  const cart = (await (
    await page.request.get(`${FRESH_HTTPS}/_p/cart`, { headers: rateHeaders(page) })
  ).json()) as CartModel & { item_count: number };
  expect(cart.item_count, "one from before, one from the order").toBe(2);

  await page.goto(link);
  await page.waitForURL(`${FRESH_HTTPS}/_p/order-again?link=invalid`);
  await expect(page.getByRole("alert")).toContainText("Tato stránka už neplatí");
  await buyer.close();
});
