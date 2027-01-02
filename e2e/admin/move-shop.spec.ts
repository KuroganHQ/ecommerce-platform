import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  createTenant,
  expectAccessible,
  magicLink,
  openPage,
  run,
  sql,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });
const owner = `move-owner-${run}@example.test`;
const slug = `move-${run}`;
let tenant: string;
let context: BrowserContext;
let page: Page;

const PRODUCTS = `<?xml version="1.0" encoding="UTF-8"?>
<SHOP>
  <SHOPITEM>
    <NAME>Glazed mug</NAME>
    <DESCRIPTION><![CDATA[<p>Fired twice.</p>]]></DESCRIPTION>
    <CATEGORIES><CATEGORY>Kitchen &gt; Mugs</CATEGORY></CATEGORIES>
    <IMAGES><IMAGE description="Blue mug">http://mocks:4010/images/demo/tee-sand.jpg</IMAGE></IMAGES>
    <GUID>11111111-1111-4111-8111-111111111101</GUID>
    <ORIG_URL>https://old-mugs.example/glazed-mug/</ORIG_URL>
    <VARIANTS>
      <VARIANT>
        <CODE>MUG-B</CODE>
        <PARAMETERS><PARAMETER><NAME>Colour</NAME><VALUE>Blue</VALUE></PARAMETER></PARAMETERS>
        <VAT>21</VAT><PRICE_VAT>290.00</PRICE_VAT><CURRENCY>CZK</CURRENCY>
        <STOCK><AMOUNT>6</AMOUNT></STOCK>
      </VARIANT>
      <VARIANT>
        <CODE>MUG-W</CODE>
        <PARAMETERS><PARAMETER><NAME>Colour</NAME><VALUE>White</VALUE></PARAMETER></PARAMETERS>
        <VAT>21</VAT><PRICE_VAT>290.00</PRICE_VAT><CURRENCY>CZK</CURRENCY>
      </VARIANT>
    </VARIANTS>
  </SHOPITEM>
  <SHOPITEM>
    <NAME>Priceless vase</NAME>
    <GUID>11111111-1111-4111-8111-111111111102</GUID>
    <CODE>VASE</CODE><CURRENCY>CZK</CURRENCY><STOCK><AMOUNT>1</AMOUNT></STOCK>
  </SHOPITEM>
</SHOP>`;
const ORDERS = [
  "No;Placed;Sum;currency;email;statusName;itemName;itemAmount;itemCode;itemUnitPriceWithVat",
  "2026001;2026-11-02 10:15:00;339,00;CZK;mira@example.test;Vyřízena;Glazed mug;1;MUG-B;290,00",
  "2026001;2026-11-02 10:15:00;339,00;CZK;mira@example.test;Vyřízena;By post;1;SHIPPING1;49,00",
  "2026002;2026-11-03 11:00:00;290,00;CZK;mira@example.test;Nevyřízena;Glazed mug;1;MUG-B;290,00",
].join("\n");

const file = (name: string, text: string) => ({
  name,
  mimeType: "text/plain",
  buffer: Buffer.from(text),
});
const card = (name: string) => page.getByRole("region", { name, exact: true });

test.beforeAll(async ({ browser }) => {
  tenant = createTenant(slug, `Move ${run}`, owner).tenant_id;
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

test("starts from the old shop's address and says what nobody can move", async () => {
  await openPage(page, "Settings", "Import", "Move a whole shop");
  await expect(card("Nobody can move these")).toContainText("Passwords");
  await expectAccessible(page, "move-start");
  await page.getByRole("radio", { name: "Shoptet" }).check();
  await page.getByRole("textbox", { name: "Address of your shop" }).fill("www.old-mugs.example/");
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await expect(page.getByText("Moving from www.old-mugs.example", { exact: true })).toBeVisible();
});

test("leads to the files and asks for columns it does not know", async () => {
  await expect(card("Products")).toContainText("Produkty → Export");
  const check = page.getByRole("button", { name: "Check what will be moved" });
  await expect(check).toBeDisabled();
  await card("Products")
    .getByLabel(/^Upload the file/)
    .setInputFiles(file("productsComplete.xml", PRODUCTS));
  await expect(card("Products").getByText("We understand this file")).toBeVisible();
  await card("Customers")
    .getByLabel(/^Upload the file/)
    .setInputFiles(file("a.csv", "PK"));
  await expect(card("Customers").getByRole("alert")).toContainText("This is an Excel file");

  await card("Past orders")
    .getByLabel(/^Upload the file/)
    .setInputFiles(file("orders.csv", ORDERS));
  await expect(card("Past orders").getByText("We do not know these columns")).toBeVisible();
  await expect(check).toBeDisabled();
  await expectAccessible(page, "move-files");
  await card("Past orders").getByLabel("Order number").selectOption("No");
  await card("Past orders").getByLabel("Date").selectOption("Placed");
  await card("Past orders").getByLabel("Total with VAT").selectOption("Sum");
  await card("Past orders").getByRole("button", { name: "Save the columns" }).click();
  await expect(card("Past orders").getByText("We understand this file")).toBeVisible();
});

test("keeps the open move first on Home", async () => {
  await page.goto("/");
  await expect(card("Your shop is moving")).toContainText(
    "You started moving www.old-mugs.example.",
  );
  await card("Your shop is moving").getByRole("link", { name: "Go on with the move" }).click();
  await expect(card("Products").getByText("productsComplete.xml")).toBeVisible();
});

test("reports before it writes anything", async () => {
  test.setTimeout(240_000);
  await page.getByRole("button", { name: "Check what will be moved" }).click();
  await expect(page.getByRole("heading", { name: "We have read your old shop" })).toBeVisible({
    timeout: 60_000,
  });
  const have = card("What you will have");
  await expect(have.getByRole("listitem").filter({ hasText: "Products" })).toContainText(
    "Glazed mug, Priceless vase",
  );
  await expect(have.getByRole("listitem").filter({ hasText: "Past orders" })).toContainText("629");
  const hand = card("What needs your hand");
  await expect(hand).toContainText("Products without a price arrive as drafts.");
  await expect(hand).toContainText("Orders that are not finished.");
  await expect(hand).toContainText("2026002");
  await expectAccessible(page, "move-report");
  expect(sql(`SELECT count(*) FROM products WHERE tenant_id = '${tenant}'`)).toBe("0");
  expect(sql(`SELECT count(*) FROM archived_orders WHERE tenant_id = '${tenant}'`)).toBe("0");
});

test("moves the shop and ends with the list for switching over", async () => {
  test.setTimeout(240_000);
  await page.getByRole("button", { name: "Move it into my shop" }).first().click();
  await expect(page.getByRole("heading", { name: "Your shop is here" })).toBeVisible({
    timeout: 90_000,
  });
  await expect(card("Before you switch over")).toContainText("Place a test order");
  await expect(page.getByText("All 1 pictures are here.")).toBeVisible({ timeout: 90_000 });
  await expectAccessible(page, "move-done");
  const products = sql(
    `SELECT string_agg(t.slug || ':' || p.status, ',' ORDER BY t.slug) FROM products p
     JOIN product_translations t ON t.product_id = p.id WHERE p.tenant_id = '${tenant}'`,
  );
  expect(products).toBe("glazed-mug:active,priceless-vase:draft");
  expect(
    sql(
      `SELECT to_path FROM redirects WHERE tenant_id = '${tenant}' AND from_path = '/glazed-mug'`,
    ),
  ).toBe("/p/glazed-mug");
  expect(sql(`SELECT count(*) FROM email_messages WHERE tenant_id = '${tenant}'`)).toBe("0");

  await page.goto("/data/archived-orders");
  await page.getByText("Show items").first().click();
  await page.goto("/");
  await expect(card("Your shop is moving")).toHaveCount(0);
});

test("the CSV import leaves a moved order alone and does not count it", async () => {
  await openPage(page, "Settings", "Import", "CSV import");
  await page.getByLabel("What to import").selectOption({ label: "Old orders" });
  const orders = [
    "order_number,placed_at,email,currency,total",
    "2026001,2026-12-01,petr@example.test,CZK,100",
    "DAILY-1,2026-12-01,petr@example.test,CZK,50",
  ].join("\n");
  await page.getByLabel("CSV file (at most 20 MB)").setInputFiles(file("daily.csv", orders));
  await page.getByRole("button", { name: "Upload and check" }).click();
  const errors = page.getByRole("table", { name: "Rows with errors" });
  await expect(errors.getByRole("row", { name: /^2 / })).toContainText("order 2026001 came with", {
    timeout: 30_000,
  });
  await page.getByRole("button", { name: /^Import 1 / }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Import", exact: true }).click();
  await expect(
    page.getByRole("status").getByText("Imported, 1 row with errors", { exact: true }),
  ).toBeVisible({ timeout: 30_000 });
  await openPage(page, "Settings", "Import", "CSV import");
  await expect(page.getByText("1 imported, rows with errors: 1")).toBeVisible();
  expect(
    sql(
      `SELECT string_agg(email, ',' ORDER BY number) FROM archived_orders
       WHERE tenant_id = '${tenant}' AND number IN ('2026001', 'DAILY-1')`,
    ),
  ).toBe("mira@example.test,petr@example.test");
});

test("opens the next run from the same shop and says what it will change", async () => {
  test.setTimeout(240_000);
  await page.goto("/move");
  await page.getByRole("button", { name: "Bring what is new", exact: true }).click();
  await expect(page.getByText("Moving from www.old-mugs.example", { exact: true })).toBeVisible();

  const check = page.getByRole("button", { name: "Check what will be moved" });
  const products = card("Products").getByLabel(/^Upload the file/);
  await products.setInputFiles(file("newer.xml", PRODUCTS.replace("290", "310")));
  await expect(card("Products").getByText("We understand this file")).toBeVisible();
  await check.click();
  await expect(page.getByRole("heading", { name: "We have read your old shop" })).toBeVisible({
    timeout: 60_000,
  });
  await expect(card("Good to know")).toContainText("Prices that changed in the old shop.");
  await expectAccessible(page, "move-again");
  await page.getByRole("button", { name: "Change the files" }).click();
  await card("Past orders")
    .getByLabel(/^Upload the file/)
    .setInputFiles(file("orders.csv", ORDERS));
  await expect(card("Past orders").getByText("We do not know these columns")).toBeVisible();
  await expect(page.getByRole("button", { name: "Move it into my shop" })).toHaveCount(0);
  await expect(check).toBeDisabled();

  sql(
    `UPDATE shop_moves SET status = 'failed', failed_step = 'reading', error = 'columns_missing',
            error_detail = 'orders' WHERE tenant_id = '${tenant}' AND status = 'collecting'`,
  );
  await page.reload();
  await expect(page.getByText("We do not know some columns of Past orders.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Go on", exact: true })).toHaveCount(0);

  await page.getByRole("button", { name: "End the move" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "End the move" }).click();
  await expect(page.getByRole("heading", { name: "Your shop is here" })).toBeVisible();
  expect(
    sql(`SELECT string_agg(status, ',' ORDER BY id) FROM shop_moves WHERE tenant_id = '${tenant}'`),
  ).toBe("done,cancelled");
});
