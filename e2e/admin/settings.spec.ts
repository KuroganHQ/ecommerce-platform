import { readFile } from "node:fs/promises";
import { type BrowserContext, expect, type Locator, type Page, test } from "@playwright/test";
import { tabTo } from "../keyboard";
import { testContext } from "../rate-client";
import {
  createTenant,
  expectAccessible,
  hold,
  magicLink,
  openPage,
  run,
  sql,
  tooWide,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const owner = `settings-${run}@example.test`;
let context: BrowserContext;
let page: Page;
let tenant: string;

const row = (name: string) =>
  page
    .getByRole("main")
    .getByRole("listitem")
    .filter({ has: page.getByRole("heading", { name }) });
const offer = (method: string) =>
  page.getByRole("switch", { name: `Offer at checkout: ${method}`, exact: true });
const flip = (method: string) => offer(method).locator("xpath=following-sibling::div[1]");

async function fitsPhone() {
  const desktop = page.viewportSize() ?? { width: 1280, height: 860 };
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await tooWide(page)).toEqual([]);
  await page.setViewportSize(desktop);
}

test.beforeAll(async ({ browser }) => {
  tenant = createTenant(`settings-${run}`, `Settings ${run}`, owner).tenant_id;
  context = await testContext(browser);
  page = await context.newPage();
  await useEnglish(page);
  const since = new Date(Date.now() - 1000);
  await page.goto("/login");
  await page.getByLabel("Email").fill(owner);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await page.goto(await magicLink(owner, since));
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
});
test.afterAll(async () => {
  await context?.close();
});

test("a payment method is offered as soon as it is switched on", async () => {
  await openPage(page, "Settings", "Payments and tax", "Payments");
  await expect(offer("Cash on delivery")).not.toBeChecked();
  await flip("Cash on delivery").click();
  await expect(page.getByText("Cash on delivery is on")).toBeVisible();
  await expect(offer("Cash on delivery")).toBeChecked();

  sql(`UPDATE payment_methods SET name_i18n = '{"en": "Pay the courier"}'
    WHERE tenant_id = '${tenant}' AND kind = 'cod'`);
  await flip("Cash on delivery").click();
  await expect(page.getByText("Cash on delivery is off")).toBeVisible();
  await expect(row("Cash on delivery"), "a switch keeps the rest").toContainText("Pay the courier");
  await expect(row("Cash on delivery")).toContainText("Off");
});

test("bank transfer says what it needs, and the account is set on the same page", async () => {
  await flip("Bank transfer").click();
  await expect(row("Bank transfer")).toContainText("Not offered yet");
  await row("Bank transfer").getByRole("button", { name: "Set it up below" }).click();
  await expect(page.locator("#receiving-account")).toBeFocused();
  await row("Bank account").getByText("Add an account").click();
  await row("Bank account").getByLabel("IBAN").fill("CZ6508000000192000145399");
  await row("Bank account").getByLabel("Account holder").fill("Settings s.r.o.");
  await expectAccessible(page, "payments with the account form");
  await row("Bank account").getByRole("button", { name: "Save account" }).click();
  await expect(row("Bank account")).toContainText("CZ65 0800 0000 1920 0014 5399");
  await expect(row("Bank transfer")).not.toContainText("Not offered yet");

  await row("Bank transfer").getByText("Change name and details").click();
  await row("Bank transfer").getByLabel("Time to pay", { exact: true }).fill("3");
  sql(`UPDATE payment_methods SET name_i18n = '{"en": "Wire"}', position = 7
    WHERE tenant_id = '${tenant}' AND kind = 'bank_transfer'`);
  await row("Bank transfer").getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  expect(
    sql(`SELECT enabled, timeout_minutes, name_i18n->>'en', position FROM payment_methods
      WHERE tenant_id = '${tenant}' AND kind = 'bank_transfer'`),
    "the form sends only the time, so a colleague's changes stay",
  ).toBe("t|4320|Wire|7");
  await fitsPhone();
});

test("a change meant for a replaced bank account is refused and the new one shows", async () => {
  const mine = `tenant_id = '${tenant}'`;
  sql(`UPDATE bank_accounts SET fio_token = decode(repeat('ab', 40), 'hex') WHERE ${mine}`);
  await page.reload();
  await row("Bank account").getByText("Change the account").click();
  await row("Bank account").getByText("Disconnect the Fio API").click();

  sql(`UPDATE bank_accounts SET active = false WHERE ${mine}`);
  sql(`INSERT INTO bank_accounts (id, tenant_id, market_id, currency, iban, account_name, fio_token)
    SELECT gen_random_uuid(), tenant_id, market_id, currency, 'SK3112000000198742637541',
      'Colleague s.r.o.', fio_token FROM bank_accounts WHERE ${mine}`);
  await row("Bank account").getByRole("button", { name: "Save account" }).click();

  await expect(row("Bank account")).toContainText("Another admin changed the bank account");
  await expect(row("Bank account")).toContainText("SK31 1200 0000 1987 4263 7541");
  await expect(row("Bank account").getByLabel("Account holder")).toHaveValue("Colleague s.r.o.");
  await expect(row("Bank account").getByLabel("Disconnect the Fio API")).not.toBeChecked();
  await expect(row("Bank account").getByRole("button", { name: "Save account" })).toBeDisabled();
  expect(sql(`SELECT count(fio_token) FROM bank_accounts WHERE ${mine}`)).toBe("2");
  sql(`UPDATE bank_accounts SET fio_token = NULL WHERE ${mine}`);
});

test("switching off the last real way to pay asks first", async () => {
  const dialog = page.getByRole("dialog", { name: /^Switch off Bank transfer in / });
  await flip("Bank transfer").click();
  await expect(dialog).toContainText("customers cannot finish an order");
  await expectAccessible(page, "last payment method");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(offer("Bank transfer")).toBeChecked();

  await flip("Test payment").click();
  await expect(row("Test payment")).toContainText("Test, customers see it");
  await expect(page.getByText("order without paying")).toBeVisible();
  await flip("Bank transfer").click();
  await expect(dialog).toContainText("Only test payments would stay");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await flip("Test payment").click();
  await expect(offer("Test payment")).not.toBeChecked();
  await expect(page.getByText("order without paying")).toHaveCount(0);

  let release = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  const save = "**/admin/v1/markets/*/payment-methods/bank_transfer";
  await page.route(save, async (route) => {
    if (route.request().method() === "PUT") await held;
    await route.continue();
  });
  await flip("Bank transfer").click();
  await dialog.getByRole("button", { name: "Switch off" }).click();
  await expect(offer("Test payment"), "waits for the other switch").toBeDisabled();
  release();
  await expect(offer("Test payment")).toBeEnabled();
  await page.unroute(save);
  await expect(offer("Bank transfer")).not.toBeChecked();
  expect(
    sql(`SELECT enabled FROM payment_methods WHERE tenant_id = '${tenant}'
      AND kind = 'bank_transfer'`),
  ).toBe("f");
  await flip("Bank transfer").click();
  await expect(page.getByText("Bank transfer is on")).toBeVisible();
});

test("a way to pay that could not be checked is not counted on", async () => {
  const cod = `tenant_id = '${tenant}' AND kind = 'cod'`;
  sql(`UPDATE payment_methods SET enabled = true WHERE ${cod}`);
  const shipping = "**/admin/v1/shipping-methods*";
  let fail = () => {};
  const asked = new Promise<void>((resolve) => {
    fail = resolve;
  });
  await page.route(shipping, async (route) => {
    await asked;
    await route.fulfill({ status: 500 });
  });
  await page.reload();
  await expect(offer("Bank transfer")).toBeChecked();
  await expect(offer("Bank transfer"), "waits for the shipping methods").toBeDisabled();
  fail();
  await expect(offer("Bank transfer")).toBeEnabled();
  await flip("Bank transfer").click();
  const dialog = page.getByRole("dialog", { name: /^Switch off Bank transfer in / });
  await expect(dialog).toContainText("could not be checked");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await page.unroute(shipping);
  sql(`UPDATE payment_methods SET enabled = false WHERE ${cod}`);
  await page.reload();
  await expect(offer("Cash on delivery")).not.toBeChecked();
});

test("the VAT examples are for shops that pay VAT", async () => {
  await page.goto("/settings/tax");
  const example = page.getByText(/^Example for a shop in Czechia/);
  await expect(example).toHaveCount(2);
  await page.getByText("VAT payer", { exact: true }).click();
  await expect(page.getByRole("checkbox", { name: "VAT payer" })).not.toBeChecked();
  await expect(example).toHaveCount(0);
  await expect(page.getByText(/^Allowed only while sales to consumers/)).toBeVisible();
});

test("on a phone Save stays in view on a long form", async () => {
  const desktop = page.viewportSize() ?? { width: 1280, height: 860 };
  await page.setViewportSize({ width: 390, height: 500 });
  for (const path of ["/settings/tax", "/content/pages/new", "/settings/recommendations"]) {
    await page.goto(path);
    const save = page.locator("main form button[type=submit]").first();
    await expect(save, path).toBeInViewport({ ratio: 1 });
  }
  await page.setViewportSize(desktop);
});

test("shipping prices by weight are entered in kilograms", async () => {
  await openPage(page, "Settings", "Shipping", "Shipping methods");
  await page.getByRole("button", { name: "New shipping method" }).click();
  const dialog = page.getByRole("dialog", { name: "New shipping method" });
  await dialog.getByLabel("Carrier").selectOption("ppl");
  await dialog.getByLabel("Name (English)").fill("Courier");
  await dialog.getByText("Set prices by weight").click();
  await dialog.getByRole("button", { name: "Add a weight" }).click();
  await dialog.getByLabel("Up to (kg)").fill("2,5");
  await dialog.getByLabel("Price (CZK)").last().fill("129");
  await dialog.getByRole("textbox", { name: "Delivery from (working days)" }).fill("1");
  await dialog.getByRole("textbox", { name: "Delivery to (working days)" }).fill("3");
  await expectAccessible(page, "shipping method form");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByRole("row", { name: /Courier/ })).toContainText("Up to 2.5 kg");
  expect(
    sql(`SELECT delivery_days_from || '-' || delivery_days_to FROM shipping_methods
         WHERE tenant_id = '${tenant}'`),
  ).toBe("1-3");
  expect(sql(`SELECT weight_tiers FROM shipping_methods WHERE tenant_id = '${tenant}'`)).toBe(
    '[{"up_to_g": 2500, "price_minor": 12900}]',
  );
  await fitsPhone();
});

test("dispatch days, the cut-off hour and holidays are set by keyboard", async () => {
  await openPage(page, "Settings", "Shipping", "Shipping methods");
  const card = page.getByRole("region", { name: "Dispatch days" });
  await expect(card).toContainText("No closing days");
  await card.getByRole("button", { name: "Edit dispatch days" }).press("Enter");
  const dialog = page.getByRole("dialog", { name: "Dispatch days" });
  await dialog.getByRole("checkbox", { name: "Friday" }).press("Space");
  await dialog.getByLabel("Same-day dispatch until").fill("14:00");
  await dialog.getByRole("button", { name: "Add holidays" }).press("Enter");
  const status = dialog.getByRole("status");
  await expect(status).not.toHaveText("No closing days");
  const added = Number((await status.textContent())?.replace(/\D/g, ""));
  const removals = dialog.getByRole("button", { name: /^Remove / });
  await expect(removals).toHaveCount(added);
  await removals.first().press("Enter");
  await expect(status).toHaveText(`Closing days: ${added - 1}`);
  await expect(removals.first(), "the focus stays in the list").toBeFocused();
  await expectAccessible(page, "dispatch days form");
  await dialog.getByRole("button", { name: "Save" }).press("Enter");
  await expect(dialog).toBeHidden();
  await expect(card).toContainText("14:00");
  expect(
    sql(`SELECT concat_ws(' ', weekdays, cutoff, cardinality(closed_days))
         FROM dispatch_calendars WHERE tenant_id = '${tenant}'`),
  ).toBe(`{1,2,3,4} 14:00:00 ${added - 1}`);
  await expectAccessible(page, "dispatch days");
  await fitsPhone();
});

test("cash at the shop's own counter needs a confirmation that the shop records it", async () => {
  const mine = `tenant_id = '${tenant}' AND carrier = 'personal_pickup'`;
  const confirmed = () =>
    sql(`SELECT counter_recording_confirmed_at IS NOT NULL FROM shipping_methods WHERE ${mine}`);
  const create = page.getByRole("dialog", { name: "New shipping method" });
  const own = create.getByRole("checkbox", { name: /^We record these payments ourselves/ });
  const openCounter = async () => {
    await openPage(page, "Settings", "Shipping", "Shipping methods");
    await page.getByRole("button", { name: "New shipping method" }).click();
    await create.getByLabel("Name (English)").fill("Our shop");
    await create.getByText("Allow cash on delivery").click();
    await expect(own, "a carrier collects it").toHaveCount(0);
    await create.getByLabel("Carrier").selectOption("personal_pickup");
  };
  const settleIn = async (country: string) => {
    await openPage(page, "Settings", "Payments and tax", "Tax");
    if (country === "SK") await page.getByText("VAT payer", { exact: true }).click();
    await page.getByLabel("Country of establishment").selectOption(country);
    const saved = page.waitForResponse(
      (r) => r.url().endsWith("/tax-profile") && r.request().method() === "PUT",
    );
    await page.getByRole("button", { name: "Save", exact: true }).click();
    expect((await saved).status()).toBe(200);
  };
  await page.goto("/settings/tax");
  await openCounter();
  await expect(own, "the country is not known yet").toHaveCount(0);
  await create.getByRole("button", { name: "Cancel" }).click();
  await settleIn("SK");
  await openCounter();
  await expect(create).toContainText("eKasa");
  await create.getByRole("button", { name: "Cancel" }).click();
  await settleIn("CZ");
  await openCounter();
  await expect(create).toContainText("MOJE eet");
  await create.getByRole("button", { name: "Save" }).click();
  await expect(create.getByRole("alert").last()).toContainText("First confirm");
  await own.focus();
  await page.keyboard.press("Space");
  await expectAccessible(page, "counter payment confirmation");
  await create.getByRole("button", { name: "Save" }).click();
  await expect(create).toBeHidden();
  const notice = page.getByRole("main").getByText("Record counter payments yourself");
  await expect(page.getByRole("row", { name: /Our shop/ })).toBeVisible();
  await expect(notice).toHaveCount(0);
  expect(confirmed()).toBe("t");

  sql(`UPDATE shipping_methods SET counter_recording_confirmed_at = NULL,
    counter_recording_confirmed_by = NULL WHERE ${mine}`);
  await page.reload();
  await expect(notice).toBeVisible();
  await expectAccessible(page, "counter payment notice");
  await fitsPhone();
  await page.getByRole("button", { name: "Confirm: Our shop" }).click();
  const edit = page.getByRole("dialog", { name: "Our shop" });
  await edit.getByText(/^We record these payments ourselves/).click();
  await edit.getByRole("button", { name: "Save" }).click();
  await expect(edit).toBeHidden();
  await expect(notice).toHaveCount(0);
  expect(confirmed()).toBe("t");
});

test("a market is made of countries and languages picked by name", async () => {
  await openPage(page, "Settings", "Shop", "Markets");
  await page.getByRole("button", { name: "New market" }).click();
  const dialog = page.getByRole("dialog", { name: "New market" });
  await dialog.getByLabel("Name").fill("Slovensko");
  await dialog.getByLabel("Country 1").selectOption({ label: "Slovakia" });
  await dialog.getByLabel("Currency").selectOption("EUR");
  await dialog.getByText("Slovak", { exact: true }).click();
  await dialog.getByLabel("Main language").selectOption({ label: "Slovak" });
  await expectAccessible(page, "new market");
  await dialog.getByRole("button", { name: "Create" }).click();
  await expect(dialog).toBeHidden();
  const market = page.getByRole("row", { name: /Slovensko/ });
  await expect(market).toContainText("Czech and Slovak");
  await expect(market).toContainText("Main language: Slovak");
  expect(
    sql(`SELECT code, country_codes, default_locale, locales FROM markets
      WHERE tenant_id = '${tenant}' AND currency = 'EUR'`),
  ).toBe("sk|{SK}|sk|{cs,sk}");
  await fitsPhone();
});

test("a market is corrected by keyboard until its first order fixes the currency", async () => {
  await openPage(page, "Settings", "Shop", "Markets");
  const row = page.getByRole("row", { name: /Slovensko/ });
  const dialog = page.getByRole("dialog", { name: "Edit market Slovensko" });
  const press = async (target: Locator, key = "Enter") => {
    await tabTo(page, target);
    await page.keyboard.press(key);
  };
  const edit = async () => {
    await press(row.getByRole("button", { name: "Slovensko" }));
    await press(page.getByRole("dialog").getByRole("button", { name: "Edit" }));
    await expect(dialog).toBeVisible();
  };
  const market = () =>
    sql(`SELECT country_codes, currency, default_locale, locales FROM markets
      WHERE tenant_id = '${tenant}' AND name = 'Slovensko'`);

  await edit();
  await expectAccessible(page, "edit market");
  sql(`UPDATE markets SET country_codes = '{SK,CZ}'
    WHERE tenant_id = '${tenant}' AND name = 'Slovensko'`);
  await dialog.getByLabel("Currency").selectOption("PLN");
  await press(dialog.getByRole("checkbox", { name: "Czech" }), "Space");
  await expect(dialog.getByRole("status").last()).toContainText("stay saved");
  const saving = await hold(page, "**/admin/v1/markets/*", "PATCH");
  await press(dialog.getByRole("button", { name: "Save" }));
  await saving.asked();
  await page.keyboard.press("Escape");
  await expect(dialog, "the answer finds the dialog it belongs to").toBeVisible();
  await expect(dialog.getByLabel("Name")).toBeDisabled();
  saving.answer();
  await expect(dialog).toBeHidden();
  await page.unroute("**/admin/v1/markets/*");
  await expect(row.getByText("Slovensko", { exact: true })).toBeFocused();
  await expect(row).toContainText("PLN");
  expect(market(), "another admin added a country meanwhile").toBe("{SK,CZ}|PLN|sk|{sk}");

  sql(`WITH m AS (SELECT * FROM markets WHERE tenant_id = '${tenant}' AND name = 'Slovensko'),
    c AS (INSERT INTO carts (tenant_id, market_id, locale, currency, status)
      SELECT tenant_id, id, 'sk', currency, 'converted' FROM m RETURNING *)
    INSERT INTO orders (tenant_id, number, market_id, cart_id, email, locale, currency, status,
      payment_status, fulfillment_status, ship_to_country, vat_payer, subtotal_minor,
      discount_minor, shipping_minor, payment_fee_minor, tax_minor, rounding_minor, total_minor,
      vat_recap, shipping_method_snapshot, payment_method)
    SELECT tenant_id, 1, market_id, id, 'buyer@example.test', 'sk', currency, 'cancelled',
      'unpaid', 'unfulfilled', 'SK', true, 100, 0, 0, 0, 0, 0, 100, '[]', '{}', 'cod' FROM c`);
  await edit();
  await dialog.getByLabel("Currency").selectOption("EUR");
  await press(dialog.getByRole("button", { name: "Save" }));
  await expect(dialog.getByRole("alert")).toContainText("already has orders");
  await expect(dialog.getByText(/can no longer change/)).toBeVisible();
  await expect(dialog.getByLabel("Currency")).toHaveCount(0);
  await expect(dialog).toContainText("Currency: PLN");
  await expectAccessible(page, "market with orders");
  await press(dialog.getByRole("checkbox", { name: "Czech" }), "Space");
  await press(dialog.getByRole("button", { name: "Save" }));
  await expect(dialog).toBeHidden();
  expect(market()).toBe("{SK,CZ}|PLN|sk|{cs,sk}");
  await fitsPhone();
});

test("a market says how long goods can be returned and who pays for it", async () => {
  await openPage(page, "Settings", "Shop", "Markets");
  const open = () => page.getByRole("button", { name: "Slovensko" }).click();
  const details = page.getByRole("dialog", { name: "Slovensko", exact: true });
  const dialog = page.getByRole("dialog", { name: "Edit market Slovensko" });
  const days = dialog.getByLabel("Days customers have to return goods");
  const free = dialog.getByRole("checkbox", { name: "The shop pays the postage for returns" });
  const save = async () => {
    await dialog.getByRole("button", { name: "Save" }).click();
    await expect(dialog).toBeHidden();
  };
  const stored = () =>
    sql(`SELECT returns_days, returns_free FROM markets
      WHERE tenant_id = '${tenant}' AND name = 'Slovensko'`);
  expect(stored()).toBe("|f");
  await open();
  await expect(details).toContainText("Only the 14 days to withdraw that the law gives");
  await details.getByRole("button", { name: "Edit" }).click();
  await expect(free).toBeDisabled();
  await days.fill("13");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog).toContainText("Enter a whole number from 14 to 365");
  await expect(days).toBeFocused();
  await expectAccessible(page, "returns of a market");
  await days.fill("30");
  await dialog.getByText("The shop pays the postage for returns").click();
  await save();
  expect(stored()).toBe("30|t");
  await open();
  await expect(details).toContainText("Within 30 days, free");
  await details.getByRole("button", { name: "Edit" }).click();
  await days.fill("");
  await expect(free).not.toBeChecked();
  await save();
  expect(stored()).toBe("|f");
  await fitsPhone();
});

test("the activity log tells all of it in sentences", async () => {
  await openPage(page, "Settings", "Team and security", "Activity log");
  const log = page.getByRole("table", { name: "Activity log" });
  for (const sentence of [
    "Created market Slovensko",
    "Changed market Slovensko",
    "Created shipping method Courier",
    "Changed the bank account",
    "Changed payment method Bank transfer · On",
    "Changed payment method Cash on delivery · Off",
    "Confirmed that the shop itself records counter payments for shipping method Our shop",
  ])
    await expect(log.getByRole("row", { name: sentence }).first()).toContainText("You");
  await expectAccessible(page, "activity log");
  await fitsPhone();

  const add = page.getByRole("button", { name: "Add filter" });
  const panel = page.getByRole("dialog", { name: "Filter the list" });
  await add.click();
  await panel.getByRole("tab", { name: "Who" }).click();
  await panel.getByText("Platform operator").click();
  await panel.getByRole("button", { name: "Done" }).click();
  await expect(log.getByRole("row", { name: "Created the shop" })).toBeVisible();
  await expect(log.getByRole("row", { name: "Created market" })).toHaveCount(0);
  await page.getByRole("button", { name: "Remove filter: Who" }).click();
  await expect(log.getByRole("row", { name: "Created market Slovensko" })).toBeVisible();

  const search = page.getByRole("searchbox", { name: /^Order number, product/ });
  await search.fill("courier");
  await expect(log.getByRole("row", { name: "Created market Slovensko" })).toHaveCount(0);
  await expect(log.getByRole("row", { name: "Created shipping method Courier" })).toBeVisible();
  await search.fill("");
  await add.click();
  await panel.getByRole("tab", { name: "Date of the change" }).click();
  await panel.getByLabel("From", { exact: true }).fill("2099-01-01");
  await panel.getByRole("button", { name: "Apply" }).click();
  await panel.getByRole("button", { name: "Done" }).click();
  await expect(page.getByText("Nothing matches the search and the filters")).toBeVisible();
  await expectAccessible(page, "activity log without a match");
  await page.getByRole("button", { name: "Clear filters" }).click();
  await expect(log.getByRole("row", { name: "Created market Slovensko" })).toBeVisible();

  await page.goto("/audit-log?q=courier&area=settings");
  await expect(log.getByRole("row", { name: "Created shipping method Courier" })).toBeVisible();
  const download = page.waitForEvent("download");
  await page.getByRole("button", { name: /^Export \d+ rows?$/ }).click();
  const csv = await readFile(await (await download).path(), "utf8");
  expect(csv).toContain("When;Who;Area;What happened;What it is about");
  expect(csv).toMatch(/;Settings;Created shipping method;/);
});

test("a sign-in link needs only the email", async ({ browser }) => {
  const fresh = await testContext(browser);
  const p = await fresh.newPage();
  await useEnglish(p);
  await p.goto("/login");
  await p.getByRole("button", { name: "Email me a sign-in link" }).click();
  await expect(p.getByRole("heading", { name: "Sign in with a link" })).toBeVisible();
  await expect(p.getByLabel("Password")).toHaveCount(0);
  await expectAccessible(p, "sign in with a link");
  await p.getByLabel("Email").fill(owner);
  await p.getByRole("button", { name: "Email me a sign-in link" }).click();
  await expect(p.getByRole("status")).toContainText(owner);
  await fresh.close();
});

test("each person's emails are switched one by one, and the limit switches stock on for owners", async () => {
  await openPage(page, "Settings", "Emails", "Emails to staff");
  const email = (kind: string) =>
    page.getByRole("switch", { name: `${kind}: ${owner}`, exact: true });
  await expect(email("New order")).toBeChecked();
  await expect(email("Low stock")).not.toBeChecked();
  await expectAccessible(page, "emails to staff");
  await fitsPhone();

  await page.getByLabel("Limit in pieces").fill("some");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Enter a whole number.")).toBeVisible();
  await page.getByLabel("Limit in pieces").fill("5");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Limit saved")).toBeVisible();
  await expect(email("Low stock")).toBeChecked();

  await email("New order").focus();
  await page.keyboard.press("Space");
  await expect(email("New order")).not.toBeChecked();
  await expect(email("New order"), "the keyboard stays where it was").toBeFocused();
  await page.reload();
  await expect(email("New order")).not.toBeChecked();
  await expect(email("Low stock")).toBeChecked();
  await expect(page.getByLabel("Limit in pieces")).toHaveValue("5");
});
