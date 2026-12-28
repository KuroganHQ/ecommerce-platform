import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, run, sql, tooWide } from "../admin/support";
import { tabTo } from "../keyboard";
import {
  acceptAndPlace,
  CZ,
  checkoutReady,
  detailsForm,
  FRESH_HTTPS,
  fillContactAndAddress,
  newPage,
  postDetails,
  sameOriginReview,
  securityContext,
  toCheckout,
} from "./support";

const NAME = `GLS místo ${run}`;
const shops = "(SELECT id FROM platform.tenants WHERE slug IN ('demo', 'demo-fresh'))";
const POINTS = "**/_p/checkout/pickup-points*";

test.beforeAll(() => {
  sql(`INSERT INTO enabled_carriers (tenant_id, carrier)
       SELECT id, 'gls' FROM platform.tenants WHERE slug IN ('demo', 'demo-fresh')
       ON CONFLICT DO NOTHING`);
  sql(`INSERT INTO shipping_methods (tenant_id, market_id, carrier, name_i18n, price_minor,
           cod_allowed, cod_fee_minor, active, position)
       SELECT tenant_id, id, 'gls_point', '{"cs": "${NAME}"}', 7900, true, 3900, true, 9
       FROM markets WHERE tenant_id IN ${shops} AND 'CZ' = ANY(country_codes)`);
});
test.afterAll(() => {
  sql(`UPDATE shipping_methods SET active = false WHERE name_i18n->>'cs' = '${NAME}'`);
});

const gls = (page: Page) => page.getByRole("radio", { name: NAME });
const search = (page: Page) => page.getByLabel("Město, ulice nebo PSČ výdejního místa");
const summary = (page: Page) => page.getByRole("status").filter({ hasText: /výdejní|Nic jsme/ });
const chosen = (page: Page) => page.getByTestId("pickup-point");
const point = (page: Page, name: RegExp) =>
  page.getByTestId("pickup-points").getByRole("button", { name });
const cash = (page: Page) => page.getByRole("radio", { name: /Dobírka/ });

test("a shopper finds a box by keyboard on a phone, and cash follows the point", async ({
  browser,
}) => {
  const page = await newPage(browser);
  await page.setViewportSize({ width: 390, height: 844 });
  await toCheckout(page, CZ, "tricko-basic");
  await fillContactAndAddress(page, `gls-${run}@example.test`);
  await gls(page).check();
  await expect(summary(page)).toHaveText("Nalezena 2 výdejní místa.");
  await search(page).fill("ostrava");
  await expect(summary(page)).toHaveText(
    "Zobrazeno 20 z 22 výdejních míst. Doplňte ulici nebo PSČ.",
  );
  await search(page).fill("nikde");
  await search(page).press("Enter");
  await expect(summary(page)).toHaveText("Nic jsme nenašli. Zkuste město nebo PSČ.");
  await expect(page.getByRole("alert")).toHaveCount(0);

  await search(page).fill("praha 771/61");
  const box = point(page, /Zkušební 771\/61/);
  await expect(box).toContainText("Nonstop");
  await expect(box).toContainText("Bez platby na dobírku");
  await expectAccessible(page, "GLS points in the checkout");
  expect(await tooWide(page)).toEqual([]);
  await search(page).focus();
  await tabTo(page, box);
  await page.keyboard.press("Enter");
  await expect(chosen(page)).toContainText("Zkušební 771/61");
  const change = page.getByRole("button", { name: "Změnit výdejní místo" });
  await expect(change).toBeFocused();
  await expect(search(page)).toHaveCount(0);
  await expect(cash(page)).toBeDisabled();
  await expect(page.getByText("Na tomto výdejním místě nejde platit dobírkou.")).toBeVisible();

  await change.press("Enter");
  await point(page, /Vzorová trafika/).click();
  await expect(chosen(page)).toContainText("Vzorová 12");
  await cash(page).check();
  await expect(cash(page)).toBeChecked();
  await change.click();
  await point(page, /Zkušební 771\/61/).click();
  await expect(cash(page)).not.toBeChecked();
  await expect(page.getByRole("status").filter({ hasText: "nejde platit dobírkou" })).toBeVisible();

  await page.getByRole("radio", { name: /Testovací platba/ }).check();
  await acceptAndPlace(page);
  const phone = page.locator('input[autocomplete="tel"]');
  await expect(phone).toBeFocused();
  await expect(phone).toHaveAttribute("aria-invalid", "true");
  await phone.fill("+420 777 123 456");
  await page.getByRole("button", { name: "Objednat s povinností platby" }).click();
  await page.waitForURL(/\/(o|_p\/fake-pay)\//);
  const kept = sql(
    `SELECT pickup_point->>'id' FROM orders WHERE email = 'gls-${run}@example.test'`,
  );
  expect(kept).toBe("CZ11000-PLOCKER901");
  await page.context().close();
});

test("a list that does not load can be asked again, and a closed point opens the list", async ({
  browser,
}) => {
  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-basic");
  await fillContactAndAddress(page, `gls-gone-${run}@example.test`);
  await page.locator('input[autocomplete="tel"]').fill("+420 777 123 456");
  await page.route(POINTS, (route) =>
    route.fulfill({ status: 503, json: { code: "unavailable" } }),
  );
  await gls(page).check();
  await expect(page.getByText("Seznam výdejních míst teď nejde načíst.")).toBeVisible();
  await page.unroute(POINTS);
  await page.getByRole("button", { name: "Zkusit znovu" }).click();
  await expect(search(page)).toBeFocused();
  await point(page, /Vzorová trafika/).click();
  await expect(chosen(page)).toContainText("Vzorová 12");
  await page.getByRole("radio", { name: /Testovací platba/ }).check();
  await page.route("**/_p/checkout/place-order", (route) =>
    route.fulfill({
      status: 409,
      contentType: "application/problem+json",
      json: { type: "about:blank", title: "", status: 409, code: "pickup_point_gone" },
    }),
  );
  await acceptAndPlace(page);
  await expect(page.getByRole("alert")).toContainText("už nepřijímá balíky");
  await expect(point(page, /Vzorová trafika/)).toBeVisible();
  await expect(page.locator('input[autocomplete="name"]')).toHaveValue("Jana Nováková");
  await page.context().close();
});

test("a checkout on the shop's own address finds a point and asks for the phone", async ({
  browser,
}) => {
  const context = await securityContext(browser);
  const page = await context.newPage();
  await sameOriginReview(page, FRESH_HTTPS, `gls-own-${run}@example.test`);
  await gls(page).check();
  await point(page, /Zkušební 771\/61/).click();
  await expect(chosen(page)).toContainText("Zkušební 771/61");
  const toContact = page.getByRole("link", { name: /^Upravit: / });
  await toContact.click();
  await page.waitForURL(/edit=contact/);
  await detailsForm(page, "contact").locator('[name="phone"]').fill("+420 777 123 456");
  expect(await postDetails(page, "contact"), "the contact post").toBe(303);
  await checkoutReady(page);
  await expect(chosen(page)).toContainText("Zkušební 771/61");
  await expect(toContact).toHaveCount(0);
  await context.close();
});

test("points of the last country cannot be chosen for the next one", async ({ browser }) => {
  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-basic");
  await fillContactAndAddress(page, `gls-land-${run}@example.test`);
  await page.route("**/_p/checkout/payment", async (route) => {
    const response = await route.fetch();
    const json = { ...(await response.json()), ship_to_countries: ["CZ", "SK"] };
    await route.fulfill({ response, json });
  });
  await page.getByRole("radio", { name: /Testovací platba/ }).check();
  await gls(page).check();
  await expect(point(page, /Vzorová trafika/)).toBeEnabled();
  let release = () => {};
  const held = new Promise<void>((done) => {
    release = done;
  });
  await page.route(POINTS, async (route) => {
    await held;
    await route.fulfill({ json: { points: [], total: 0, nearby: false } });
  });
  await page.getByLabel("Země").selectOption("SK");
  await expect(point(page, /Vzorová trafika/)).toBeDisabled();
  await expect(page.getByText("Načítáme výdejní místa…")).toBeVisible();
  release();
  await expect(summary(page)).toHaveText("Nic jsme nenašli. Zkuste město nebo PSČ.");
  await expect(point(page, /Vzorová trafika/)).toHaveCount(0);
  await page.context().close();
});

test("a point refused when it is chosen leads back to the search", async ({ browser }) => {
  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-basic");
  await fillContactAndAddress(page, `gls-refused-${run}@example.test`);
  await gls(page).check();
  await page.route("**/_p/checkout/shipping", (route) =>
    route.fulfill({
      status: 422,
      contentType: "application/problem+json",
      json: { type: "about:blank", title: "", status: 422, code: "pickup_point_gone" },
    }),
  );
  const row = point(page, /Vzorová trafika/);
  await search(page).focus();
  await tabTo(page, row);
  await page.keyboard.press("Enter");
  await expect(search(page)).toBeFocused();
  await expect(search(page)).toHaveAccessibleDescription(/už nepřijímá balíky/);
  await expect(row).toBeEnabled();
  await page.context().close();
});

test("the word about cash at a point goes with the point", async ({ browser }) => {
  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-basic");
  await fillContactAndAddress(page, `gls-cash-${run}@example.test`);
  await gls(page).check();
  await point(page, /Vzorová trafika/).click();
  await cash(page).check();
  await expect(cash(page)).toBeChecked();
  await page.getByRole("button", { name: "Změnit výdejní místo" }).click();
  await point(page, /Zkušební 771\/61/).click();
  const word = page.getByRole("status").filter({ hasText: "nejde platit dobírkou" });
  await expect(word).toBeVisible();
  await page.getByRole("radio", { name: /Zásilkovna – na adresu/ }).check();
  await cash(page).check();
  await expect(cash(page)).toBeChecked();
  await expect(word).toHaveCount(0);
  await page.context().close();
});
