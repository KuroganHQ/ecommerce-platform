import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, run, signInOwner, sql, tooWide } from "./support";

const demo = "(SELECT id FROM platform.tenants WHERE slug = 'demo')";
const NAME = `GLS po telefonu ${run}`;
const OTHER = `GLS druhé ${run}`;
const SKU = "LN-001-ZELENA-S";
const POINTS = "**/admin/v1/orders/pickup-points*";

let page: Page;

test.describe.configure({ mode: "serial" });
test.beforeAll(async ({ browser }) => {
  sql(`INSERT INTO enabled_carriers (tenant_id, carrier) VALUES (${demo}, 'gls')
       ON CONFLICT DO NOTHING`);
  sql(`INSERT INTO shipping_methods (id, tenant_id, market_id, carrier, name_i18n, description_i18n,
           price_minor, weight_tiers, cod_allowed, cod_fee_minor, active, position)
       SELECT gen_random_uuid(), tenant_id, id, 'gls_point', jsonb_build_object('cs', title), '{}',
           7900, '[]', true, 3900, true, 9
       FROM markets, unnest(ARRAY['${NAME}', '${OTHER}']) AS title
       WHERE tenant_id = ${demo} AND 'CZ' = ANY(country_codes)`);
  page = await signInOwner(browser);
});
test.afterAll(async () => {
  sql(
    `UPDATE shipping_methods SET active = false WHERE name_i18n->>'cs' IN ('${NAME}', '${OTHER}')`,
  );
  await page.context().close();
});

const dialog = () => page.getByRole("dialog", { name: "Choose a pickup point" });
const found = () => dialog().getByRole("status");
const label = (name: string) => page.getByLabel(name, { exact: true });

async function chooseGls() {
  await page.goto("/orders/new");
  await page.getByRole("searchbox", { name: "Find a product by name or SKU" }).fill(SKU);
  await page.getByRole("button", { name: SKU }).click();
  await label("Email").fill(`gls-${run}@example.test`);
  await label("Name").fill("Jana Nováková");
  await label("Street").fill("Dlouhá 12");
  await label("Postal code").fill("110 00");
  await label("City").fill("Praha");
  await page.getByRole("radio", { name: NAME }).check();
  await page.getByRole("button", { name: "Choose a pickup point" }).click();
}

test("staff find a GLS point by keyboard and read what is still missing", async () => {
  await chooseGls();
  await expect(found()).toHaveText("Pickup points found: 2.");
  const search = dialog().getByRole("searchbox");
  await search.fill("ostrava");
  await expect(found()).toHaveText("Showing 20 of 22 pickup points. Add a street or a postcode.");
  await expectAccessible(page, "GLS points in the phone order");
  await search.fill("252 43");
  await expect(found()).toContainText("There is no pickup point at 252 43.");
  await search.fill("praha zkusebni 61");
  await expect(found()).toHaveText("Pickup points found: 1.");
  const box = dialog().getByRole("button", { name: /Zkušební 771\/61/ });
  await expect(box).toContainText("Parcel box · open 24/7 · no cash on delivery");
  await search.press("Tab");
  await page.keyboard.press("Tab");
  await expect(box).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(dialog()).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Choose another point" })).toBeFocused();
  await expect(page.getByText("GLS Parcel Box, Zkušební 771/61, 11000 Praha 1")).toBeVisible();
  await expect(page.getByRole("radio", { name: /Cash on delivery|Dobírka/ })).toHaveCount(0);
  await page.getByRole("button", { name: "Create order" }).click();
  await expect(page.getByRole("region", { name: "Summary" }).getByRole("alert")).toHaveText(
    "Still missing: phone number, payment.",
  );
});

test("a list that does not load can be asked again, also on a phone", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.route(POINTS, (route) =>
    route.fulfill({ status: 503, json: { code: "unavailable" } }),
  );
  await chooseGls();
  await expect(dialog().getByRole("alert")).toContainText("cannot be loaded now");
  await page.unroute(POINTS);
  await dialog().getByRole("button", { name: "Try again" }).click();
  await expect(dialog().getByRole("searchbox")).toBeFocused();
  await expect(found()).toHaveText("Pickup points found: 2.");
  const overflow = () => document.documentElement.scrollWidth - window.innerWidth;
  expect(await page.evaluate(overflow)).toBeLessThanOrEqual(0);
  expect(await dialog().evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
  await page.keyboard.press("Escape");
  await expect(dialog()).toHaveCount(0);
  expect(await tooWide(page)).toEqual([]);
  await expect(label("City")).toHaveValue("Praha");
  await page.setViewportSize({ width: 1280, height: 860 });
});

test("another way of delivery asks for its own point", async () => {
  const trafika = page.getByText("Vzorová trafika, Vzorová 12, 11000 Praha 1");
  const none = page.getByText("No pickup point chosen yet.");
  const sentWithPoint = new Set<string>();
  await page.route("**/admin/v1/orders/preview", (route) => {
    const { shipping } = route.request().postDataJSON();
    if (shipping?.pickup_point) sentWithPoint.add(shipping.method_id);
    return route.continue();
  });
  await chooseGls();
  for (const next of [OTHER, /Zásilkovna – výdejní místo/]) {
    await dialog()
      .getByRole("button", { name: /Vzorová trafika/ })
      .click();
    await expect(trafika).toBeVisible();
    await expect.poll(() => sentWithPoint.size).toBe(1);
    await page.getByRole("radio", { name: next }).check();
    await expect(none).toBeVisible();
    await expect(trafika).toHaveCount(0);
    await page.getByRole("radio", { name: NAME }).check();
    await page.getByRole("button", { name: "Choose a pickup point" }).click();
  }
  expect(sentWithPoint.size).toBe(1);
  await page.unroute("**/admin/v1/orders/preview");
});

test("a country without the chosen way of delivery takes it back, with its point", async () => {
  const PREVIEW = "**/admin/v1/orders/preview";
  await page.route(PREVIEW, async (route) => {
    const order = route.request().postDataJSON();
    const abroad = order.addresses?.billing.country === "PL";
    if (abroad) order.addresses.billing.country = "CZ";
    const response = await route.fetch({ postData: order });
    const json = await response.json();
    json.checkout.ship_to_countries = ["CZ", "PL"];
    if (abroad)
      json.checkout.shipping_methods = json.checkout.shipping_methods.filter(
        (m: { carrier: string }) => m.carrier !== "gls_point",
      );
    await route.fulfill({ response, json });
  });
  await chooseGls();
  await dialog()
    .getByRole("button", { name: /Vzorová trafika/ })
    .click();
  await expect(page.getByRole("button", { name: "Choose another point" })).toBeVisible();
  await label("Country").selectOption("PL");
  await expect(page.getByRole("radio", { name: NAME })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Choose a pickup point" })).toHaveCount(0);
  const summary = page.getByRole("region", { name: "Summary" });
  await expect(summary.getByRole("alert")).toHaveText(
    "This shipping method is no longer offered. Choose another one.",
  );
  await label("Country").selectOption("CZ");
  await expect(page.getByRole("radio", { name: NAME })).not.toBeChecked();
  await page.unroute(PREVIEW);
});

test("a phone number being typed is not judged by the answer for the old one", async () => {
  await chooseGls();
  await dialog()
    .getByRole("button", { name: /Vzorová trafika/ })
    .click();
  await page.getByRole("button", { name: "Create order" }).click();
  const needed = page.getByText("The carrier needs the customer's phone number for this delivery.");
  await expect(needed).toBeVisible();
  const phone = page.getByRole("textbox", { name: "Phone", exact: true });
  await phone.fill("+420 777 123 456");
  await expect(needed).toHaveCount(0);
  await expect(page.getByText(/InPost/)).toHaveCount(0);
  await expect(phone).not.toHaveAttribute("aria-invalid", "true");
});

test("points of the last search cannot be chosen for the next one", async () => {
  await chooseGls();
  const search = dialog().getByRole("searchbox");
  await search.fill("252 43");
  await expect(found()).toContainText("There is no pickup point at 252 43.");
  const row = dialog().getByRole("listitem").getByRole("button").first();
  await expect(row).toBeEnabled();
  let release = () => {};
  const held = new Promise<void>((done) => {
    release = done;
  });
  await page.route(POINTS, async (route) => {
    await held;
    await route.continue();
  });
  await search.fill("ostrava");
  await expect(row).toBeDisabled();
  await expect(found()).toHaveText("Loading…");
  release();
  await expect(found()).toHaveText("Showing 20 of 22 pickup points. Add a street or a postcode.");
  await expect(row).toBeEnabled();
  await page.unroute(POINTS);
});
