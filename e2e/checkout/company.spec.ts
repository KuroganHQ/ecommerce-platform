import { expect, type Page, test } from "@playwright/test";
import { run, sql } from "../admin/support";
import {
  acceptAndPlace,
  CZ,
  checkoutReady,
  chooseCashOnDelivery,
  detailsForm,
  FRESH_SK,
  fakePay,
  fillAddress,
  fillContactAndAddress,
  newPage,
  order,
  postDetails,
  receiptNumber,
  SK,
  saveContact,
  securityContext,
  startSameOriginCheckout,
  toCheckout,
} from "./support";

const PHONE = { width: 375, height: 812 };
const DESKTOP = { width: 1280, height: 860 };

const TEXT = {
  [CZ]: {
    locale: "cs-CZ",
    buying: "Nakupuji na firmu",
    vat: "DIČ plátce DPH / IČ DPH (nepovinné)",
    shipping: /PPL – kurýr/,
    pay: /Testovací platba/,
    place: "Objednat s povinností platby",
  },
  [SK]: {
    locale: "sk-SK",
    buying: "Nakupujem na firmu",
    vat: "IČ DPH (nepovinné)",
    shipping: /Packeta – na adresu/,
    pay: /Testovacia platba/,
    place: "Objednať s povinnosťou platby",
  },
};

interface Snapshot {
  total: { amount_minor: number };
  vat_total: { amount_minor: number };
  company: { registration_number: string; tax_number: string; vat_number: string } | null;
  vat_decision: { treatment: string; reason: string };
}

const shownTotal = async (page: Page) =>
  Number((await page.getByTestId("checkout-total").innerText()).replace(/\D/g, ""));

const shot = (page: Page, name: string) =>
  page.screenshot({ path: test.info().outputPath(`${name}.png`), fullPage: true });

const CASES = [
  { name: "a Czech company", shop: CZ, vat: "CZ12345671", reason: "domestic_number" },
  {
    name: "a Slovak company VIES confirms",
    shop: SK,
    vat: "SK2120123451",
    reason: "vat_number_confirmed",
  },
  {
    name: "a Slovak company while VIES is down",
    shop: SK,
    vat: "SK2120123459",
    reason: "vies_unavailable",
  },
  {
    name: "a Slovak company while VIES is too slow",
    shop: SK,
    vat: "SK2120123458",
    reason: "vies_unavailable",
  },
  {
    name: "a Slovak company with a number VIES rejects",
    shop: SK,
    vat: "SK2120123450",
    reason: "vat_number_invalid",
  },
  { name: "a private person", shop: SK, vat: null, reason: "private_buyer" },
];

for (const [i, { name, shop, vat, reason }] of CASES.entries()) {
  test(`${name} pays what the checkout and the order show`, async ({ browser }) => {
    const text = TEXT[shop] ?? TEXT[SK];
    const page = await newPage(browser, text?.locale);
    await page.setViewportSize(i % 2 === 0 ? DESKTOP : PHONE);
    await toCheckout(page, shop, "tricko-oversize", 2);
    await fillContactAndAddress(page, `company-${i}-${run}@example.test`, "Bratislava");
    if (vat) {
      await page.locator('input[autocomplete="organization"]').fill("Vzor s.r.o.");
      await page.getByText(text?.buying ?? "", { exact: true }).click();
      await page.getByRole("textbox", { name: "IČO" }).fill("50123456");
      if (shop === SK) await page.locator('[name="company_tax"]').fill("2120123456");
      else await expect(page.locator('[name="company_tax"]')).toHaveCount(0);
      await page.getByRole("textbox", { name: text?.vat }).fill(vat);
    }
    await page.getByRole("radio", { name: text?.shipping }).check();
    const pay = page.getByRole("radio", { name: text?.pay });
    await expect(pay).toBeEnabled();
    await pay.check();
    await expect(pay).toBeChecked();
    const withVat = await shownTotal(page);

    await acceptAndPlace(page, text?.place);
    const exempt = reason === "vat_number_confirmed";
    if (exempt) {
      await expect(page.getByTestId("vat-note")).toContainText("Cena je bez DPH");
      expect(await shownTotal(page)).toBeLessThan(withVat);
    }
    const agreed = await shownTotal(page);
    if (exempt) {
      await shot(page, "checkout-without-vat");
      await page.getByRole("button", { name: text?.place }).click();
    }

    const token = await fakePay(page, "Pay");
    const placed = (await order(page, shop, token)) as unknown as Snapshot & {
      payment: { status: string };
    };
    expect(placed.payment.status).toBe("paid");
    expect(placed.total.amount_minor).toBe(agreed);
    expect(placed.vat_decision).toMatchObject({
      reason,
      treatment: exempt ? "intra_eu_exempt" : "standard",
    });
    if (exempt) expect(placed.vat_total.amount_minor).toBe(0);
    else expect(placed.vat_total.amount_minor).toBeGreaterThan(0);
    expect(placed.company?.vat_number ?? null).toBe(vat);
    if (vat) await expect(page.getByText(vat)).toBeVisible();
    await shot(page, "order");
    await page.context().close();
  });
}

for (const [size, viewport] of Object.entries({ phone: PHONE, desktop: DESKTOP })) {
  test(`the native-form checkout takes a company on a ${size}`, async ({ browser }) => {
    const context = await securityContext(browser, { locale: "sk-SK", viewport });
    const page = await context.newPage();
    await startSameOriginCheckout(page, FRESH_SK, "tricko-oversize");
    await saveContact(page, `company-${size}-${run}@example.test`);
    const form = detailsForm(page, "addresses");
    await fillAddress(page, "billing", {
      name: "Eva Kováčová",
      street: "Hlavná 1",
      postal_code: "811 01",
      city: "Bratislava",
    });
    await expect(form.getByRole("textbox", { name: "IČO" })).toBeHidden();
    await form.getByText("Nakupujem na firmu").click();
    await form.locator('[name="billing_company"]').fill("Vzor s.r.o.");
    await form.getByRole("textbox", { name: "IČO" }).fill("50123456");
    await form.locator('[name="company_tax"]').fill("2120123456");
    await form.locator('[name="company_vat"]').fill("SK21");
    await postDetails(page, "addresses");
    await expect(page.getByRole("alert")).toContainText("Skontrolujte IČ DPH");
    await expect(form.locator('[name="company_vat"]')).toBeFocused();
    await expect(form.locator('[name="company_vat"]')).toHaveValue("SK21");
    await shot(page, "refused-number");

    await form.locator('[name="company_vat"]').fill("SK2120123451");
    expect(await postDetails(page, "addresses")).toBe(303);
    await checkoutReady(page);
    await expect(page.getByText("IČ DPH SK2120123451")).toBeVisible();
    await expect(page.getByTestId("vat-note")).toContainText("Cena je bez DPH");
    await chooseCashOnDelivery(page, /Packeta – na adresu/, /Dobierka/);
    await shot(page, "review");
    const agreed = await shownTotal(page);
    await acceptAndPlace(page, "Objednať s povinnosťou platby");
    const number = await receiptNumber(page, "Ďakujeme za objednávku!");
    expect(
      sql(`SELECT concat_ws('|', total_minor, tax_minor, company->>'tax_number',
                  vat_decision->>'treatment', vat_decision->'vies'->>'status')
           FROM orders WHERE number = '${number}' ORDER BY placed_at DESC LIMIT 1`),
    ).toBe(`${agreed}|0|2120123456|intra_eu_exempt|valid`);
    await context.close();
  });
}
