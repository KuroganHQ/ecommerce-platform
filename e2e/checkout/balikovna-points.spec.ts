import { expect, test } from "@playwright/test";
import { run, sql } from "../admin/support";
import { acceptAndPlace, CZ, fillContactAndAddress, newPage, toCheckout } from "./support";

const NAME = `Balíkovna místo ${run}`;
const EMAIL = `balikovna-${run}@example.test`;
const demo = "(SELECT id FROM platform.tenants WHERE slug = 'demo')";

test.beforeAll(() => {
  sql(`INSERT INTO enabled_carriers (tenant_id, carrier) VALUES (${demo}, 'balikovna')
       ON CONFLICT DO NOTHING`);
  sql(`INSERT INTO shipping_methods (tenant_id, market_id, carrier, name_i18n, price_minor,
           cod_allowed, cod_fee_minor, active, position)
       SELECT tenant_id, id, 'balikovna_point', '{"cs": "${NAME}"}', 6900, true, 3900, true, 9
       FROM markets WHERE tenant_id = ${demo} AND 'CZ' = ANY(country_codes)`);
});
test.afterAll(() => {
  sql(`UPDATE shipping_methods SET active = false WHERE name_i18n->>'cs' = '${NAME}'`);
});

test("a shopper finds a Balíkovna box by the postcode of its street and pays cash there", async ({
  browser,
}) => {
  const page = await newPage(browser);
  const outside: string[] = [];
  page.on("request", (r) => {
    if (/cpost|postaonline|balikovna\.cz/.test(new URL(r.url()).host)) outside.push(r.url());
  });
  await toCheckout(page, CZ, "tricko-basic");
  await fillContactAndAddress(page, EMAIL);
  await page.getByRole("radio", { name: NAME }).check();
  await page.getByLabel("Město, ulice nebo PSČ výdejního místa").fill("100 00");
  const box = page.getByTestId("pickup-points").getByRole("button", { name: /Zkušební 12/ });
  await expect(box).toContainText("Nonstop");
  await box.click();
  await expect(page.getByTestId("pickup-point")).toContainText("Praha 10 BOX Zkušební");
  const cash = page.getByRole("radio", { name: /Dobírka/ });
  await expect(cash).toHaveAccessibleName(/V boxu Balíkovny zaplatíte předem online/);
  await cash.check();
  await acceptAndPlace(page);
  await page.waitForURL(/\/o\//);
  expect(sql(`SELECT pickup_point->>'id' FROM orders WHERE email = '${EMAIL}'`)).toBe("10008");
  expect(outside, "no script or call of the Post in checkout").toEqual([]);
  await page.context().close();
});
