import { expect, test } from "@playwright/test";
import { run, sql } from "../admin/support";
import { acceptAndPlace, CZ, fillContactAndAddress, newPage, toCheckout } from "./support";

const NAME = `DPD místo ${run}`;
const EMAIL = `dpd-${run}@example.test`;
const demo = "(SELECT id FROM platform.tenants WHERE slug = 'demo')";

test.beforeAll(() => {
  sql(`INSERT INTO enabled_carriers (tenant_id, carrier) VALUES (${demo}, 'dpd_cz')
       ON CONFLICT DO NOTHING`);
  sql(`INSERT INTO shipping_methods (tenant_id, market_id, carrier, name_i18n, price_minor,
           cod_allowed, cod_fee_minor, active, position)
       SELECT tenant_id, id, 'dpd_cz_point', '{"cs": "${NAME}"}', 7900, true, 3900, true, 9
       FROM markets WHERE tenant_id = ${demo} AND 'CZ' = ANY(country_codes)`);
});
test.afterAll(() => {
  sql(`UPDATE shipping_methods SET active = false WHERE name_i18n->>'cs' = '${NAME}'`);
});

test("a shopper orders to a DPD box and pays cash there, without a phone number", async ({
  browser,
}) => {
  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-basic");
  await fillContactAndAddress(page, EMAIL);
  await page.getByRole("radio", { name: NAME }).check();
  await page.getByLabel("Město, ulice nebo PSČ výdejního místa").fill("praha zkusebni");
  const box = page.getByTestId("pickup-points").getByRole("button", { name: /Zkušební 12/ });
  await expect(box).toContainText("Nonstop");
  await box.click();
  await expect(page.getByTestId("pickup-point")).toContainText("Zkušební 12");
  const cash = page.getByRole("radio", { name: /Dobírka/ });
  await expect(cash).toHaveAccessibleName(/V boxu DPD zaplatíte online/);
  await cash.check();
  await acceptAndPlace(page);
  await page.waitForURL(/\/o\//);
  expect(sql(`SELECT pickup_point->>'id' FROM orders WHERE email = '${EMAIL}'`)).toBe("CZ90002");
  await page.context().close();
});
