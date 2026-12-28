import { readFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import {
  acceptAndPlace,
  fakePay,
  fillContactAndAddress,
  newPage,
  order,
  SK,
  toCheckout,
} from "../checkout/support";
import { eventually, expectAccessible, run, signInOwner, sql } from "./support";

const SELLER = {
  country: "SK",
  company_id: "36123456",
  vat_id: "2020999999",
  sk_ic_dph: "SK2020999999",
};

test("staff download the e-invoice of a Slovak company, or read what it lacks", async ({
  browser,
}) => {
  sql(`INSERT INTO platform.exchange_rates (currency, fixing_date, amount, rate_milli)
       VALUES ('EUR', (now() AT TIME ZONE 'Europe/Prague')::date, 1, 24305)
       ON CONFLICT DO NOTHING`);
  const shopper = await newPage(browser, "sk-SK");
  await toCheckout(shopper, SK, "tricko-oversize", 2);
  await fillContactAndAddress(shopper, `e-invoice-${run}@example.test`, "Bratislava");
  await shopper.locator('input[autocomplete="organization"]').fill("Vzor s.r.o.");
  await shopper.getByText("Nakupujem na firmu", { exact: true }).click();
  await shopper.getByRole("textbox", { name: "IČO" }).fill("50123456");
  await shopper.locator('[name="company_tax"]').fill("2120123456");
  await shopper.getByRole("radio", { name: /Packeta – na adresu/ }).check();
  await shopper.getByRole("radio", { name: /Testovacia platba/ }).check();
  await acceptAndPlace(shopper, "Objednať s povinnosťou platby");
  const { number } = await order(shopper, SK, await fakePay(shopper, "Pay"));
  await shopper.context().close();

  const id = sql(
    `SELECT id FROM orders WHERE tenant_id = (SELECT id FROM platform.tenants WHERE slug = 'demo')
     AND number = ${Number(number)}`,
  );
  await eventually(
    () =>
      sql(`SELECT count(*) FROM invoices WHERE order_id = '${id}' AND pdf_key IS NOT NULL`) === "1",
  );
  const overrideInvoiceSupplier = (seller: Record<string, string | null>) =>
    sql(
      `UPDATE invoices SET document = jsonb_set(document, '{supplier}',
         document->'supplier' || '${JSON.stringify(seller)}') WHERE order_id = '${id}'`,
    );

  const page = await signInOwner(browser);
  const main = page.getByRole("main");
  await page.goto(`/orders/${id}`);
  await expect(main.getByRole("heading", { name: "Documents" })).toBeVisible();
  await expect(main.getByText("certified provider")).toHaveCount(0);

  overrideInvoiceSupplier(SELLER);
  await page.reload();
  await expect(
    main.getByText("Must be sent through your certified provider within 15 days."),
  ).toBeVisible();
  const [file] = await Promise.all([
    page.waitForEvent("download"),
    main.getByRole("button", { name: "E-invoice (XML)" }).click(),
  ]);
  expect(file.suggestedFilename()).toMatch(/^FV\d+\.xml$/);
  const xml = readFileSync(await file.path(), "utf8");
  expect(xml).toContain('<cbc:EndpointID schemeID="0245">2120123456</cbc:EndpointID>');
  await expectAccessible(page, "order with an e-invoice");

  overrideInvoiceSupplier({ vat_id: null });
  await page.reload();
  await expect(
    main.getByText("The e-invoice file cannot be made. Missing or not valid: your tax ID (DIČ)."),
  ).toBeVisible();
  await expect(main.getByRole("button", { name: "E-invoice (XML)" })).toHaveCount(0);
  await expect(main.getByText("Complete your own details")).toBeVisible();
  await expectAccessible(page, "order without its e-invoice");

  overrideInvoiceSupplier(SELLER);
  sql(
    `UPDATE invoices SET document = jsonb_set(document, '{currency}', '"CZK"')
     WHERE order_id = '${id}'`,
  );
  await page.reload();
  await expect(main.getByText("Missing or not valid: the VAT in euros")).toBeVisible();
  await expect(main.getByText("Complete your own details")).toHaveCount(0);
  await expect(main.getByRole("button", { name: "E-invoice (XML)" })).toHaveCount(0);
  await page.context().close();
});
