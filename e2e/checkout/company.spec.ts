import { writeFileSync } from "node:fs";
import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, run, signInOwner, sql, tooWide } from "../admin/support";
import {
  acceptAndPlace,
  CZ,
  checkoutReady,
  chooseCashOnDelivery,
  detailsForm,
  FRESH,
  FRESH_SK,
  fakePay,
  fillAddress,
  fillContactAndAddress,
  JANA,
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
  id: string;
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
  {
    name: "a Czech company",
    shop: CZ,
    vat: "CZ12345671",
    reason: "domestic_number",
    staffRead: "VAT was charged because the company is from the same country as your shop.",
  },
  {
    name: "a Slovak company VIES confirms",
    shop: SK,
    vat: "SK2120123451",
    reason: "vat_number_confirmed",
    staffRead:
      "No VAT was charged. The EU register VIES confirmed the VAT number and the goods go to another EU country.",
  },
  {
    name: "a Slovak company while VIES is down",
    shop: SK,
    vat: "SK2120123459",
    reason: "vies_unavailable",
    staffRead:
      "VAT was charged because the VAT number could not be checked in the EU register VIES. This does not mean that the number is wrong.",
  },
  {
    name: "a Slovak company while VIES is too slow",
    shop: SK,
    vat: "SK2120123458",
    reason: "vies_unavailable",
    staffRead:
      "VAT was charged because the VAT number could not be checked in the EU register VIES. This does not mean that the number is wrong.",
  },
  {
    name: "a Slovak company with a number VIES rejects",
    shop: SK,
    vat: "SK2120123450",
    reason: "vat_number_invalid",
    staffRead:
      "VAT was charged because the EU register VIES says that the VAT number is not valid.",
  },
  { name: "a private person", shop: SK, vat: null, reason: "private_buyer", staffRead: null },
];

async function staffReadTheOrder(
  page: Page,
  id: string,
  { shop, vat, staffRead }: (typeof CASES)[number],
) {
  const main = page.getByRole("main");
  const customer = main
    .locator("section")
    .filter({ has: page.getByRole("heading", { name: "Customer", exact: true }) });
  await page.goto(`/orders/${id}`);
  await expect(customer.getByRole("link", { name: /@example\.test$/ })).toBeVisible();
  if (!vat || !staffRead) {
    await expect(customer.getByRole("heading", { name: "Company" })).toHaveCount(0);
    await expect(main.getByText(/VIES|VAT was charged/)).toHaveCount(0);
  } else {
    await expect(customer.getByRole("heading", { name: "Company" })).toBeVisible();
    await expect(customer.getByText("Vzor s.r.o.").first()).toBeVisible();
    await expect(customer.locator("dt, dd")).toHaveText(
      shop === CZ
        ? ["Company ID (IČO)", "50123456", "VAT ID (DIČ)", vat]
        : ["Company ID (IČO)", "50123456", "Tax ID (DIČ)", "2120123456", "VAT ID (IČ DPH)", vat],
    );
    await expect(main.getByText(staffRead)).toBeVisible();
    await expect(main.getByText(/VIES check: .*\d{4}/)).toHaveCount(shop === CZ ? 0 : 1);
  }
  await expectAccessible(page, "the order in the admin");
  await shot(page, "admin-desktop");

  for (const locale of ["cs", "sk", "en"]) {
    const phone = await page.context().newPage();
    await phone.setViewportSize({ width: 390, height: 844 });
    await phone.addInitScript((l) => localStorage.setItem("admin.locale", l), locale);
    await phone.goto(`/orders/${id}`);
    await expect(phone.getByRole("main").getByRole("heading", { level: 1 })).toBeVisible();
    await phone.waitForLoadState("networkidle");
    expect(await tooWide(phone), locale).toEqual([]);
    expect(await phone.evaluate(() => document.documentElement.scrollWidth), locale).toBe(390);
    await expectAccessible(phone, `the order on a phone in ${locale}`);
    await shot(phone, `admin-phone-${locale}`);
    await phone.close();
  }
}

for (const [i, sale] of CASES.entries()) {
  const { name, shop, vat, reason } = sale;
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

    const staff = await signInOwner(browser);
    await staffReadTheOrder(staff, placed.id, sale);
    await staff.context().close();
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
    await form.getByRole("checkbox", { name: "Nakupujem na firmu" }).check();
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

for (const [i, { name, shop, vat, reason }] of CASES.entries()) {
  if (reason === "vat_number_confirmed") continue;
  test(`the native-form checkout charges VAT to ${name}`, async ({ browser }) => {
    const text = TEXT[shop] ?? TEXT[SK];
    const context = await securityContext(browser, {
      locale: text?.locale ?? "sk-SK",
      viewport: i % 2 === 0 ? PHONE : DESKTOP,
    });
    const page = await context.newPage();
    const email = `company-native-${i}-${run}@example.test`;
    await startSameOriginCheckout(page, shop === CZ ? FRESH : FRESH_SK, "tricko-oversize");
    await saveContact(page, email);
    const form = detailsForm(page, "addresses");
    await fillAddress(page, "billing", JANA);
    if (vat) {
      await form.getByRole("checkbox", { name: text?.buying }).check();
      await form.locator('[name="billing_company"]').fill("Vzor s.r.o.");
      await form.locator('[name="company_registration"]').fill("50123456");
      if (shop === SK) await form.locator('[name="company_tax"]').fill("2120123456");
      else await expect(form.locator('[name="company_tax"]')).toBeHidden();
      await form.locator('[name="company_vat"]').fill(vat);
    }
    expect(await postDetails(page, "addresses")).toBe(303);
    await checkoutReady(page);
    await chooseCashOnDelivery(page, text?.shipping, /Dobírka|Dobierka/);
    const agreed = await shownTotal(page);
    await shot(page, "review");
    await acceptAndPlace(page, text?.place);
    await receiptNumber(page, shop === CZ ? "Děkujeme za objednávku!" : "Ďakujeme za objednávku!");
    expect(
      sql(`SELECT concat_ws('|', total_minor, tax_minor > 0, vat_decision->>'reason',
                  coalesce(company->>'vat_number', '-'))
           FROM orders WHERE email = '${email}'`),
    ).toBe(`${agreed}|t|${reason}|${vat ?? "-"}`);
    await context.close();
  });
}

async function fillSlovakCompany(page: Page, email: string) {
  await fillContactAndAddress(page, email, "Bratislava");
  await page.locator('input[autocomplete="organization"]').fill("Vzor s.r.o.");
  await page.getByText("Nakupujem na firmu", { exact: true }).click();
  await page.getByRole("textbox", { name: "IČO" }).fill("50123456");
  await page.locator('[name="company_tax"]').fill("2120123456");
  await page.getByRole("textbox", { name: "IČ DPH (nepovinné)" }).fill("SK2120123451");
}

for (const [name, sent, reason] of [
  ["Packeta confirms in Slovakia", null, "vat_number_confirmed"],
  ["Packeta knows in Czechia", "4101", "delivery_country_unconfirmed"],
  ["Packeta cannot check now", "5999", "delivery_country_unconfirmed"],
] as const) {
  test(`a pickup point ${name} decides the VAT, not what the browser sends`, async ({
    browser,
  }) => {
    const page = await newPage(browser, "sk-SK");
    await toCheckout(page, SK, "tricko-oversize", 2);
    await fillSlovakCompany(page, `company-point-${sent ?? "sk"}-${run}@example.test`);
    const saved = page.waitForRequest((r) => r.url().endsWith("/_p/checkout/shipping"));
    await page.getByRole("radio", { name: /Packeta – výdajné miesto/ }).check();
    await page
      .frameLocator('iframe[title="Packeta"]')
      .getByRole("button", { name: /Z-BOX Bratislava/ })
      .dispatchEvent("click");
    await expect(page.getByTestId("pickup-point")).toContainText("Z-BOX Bratislava");
    if (sent) {
      const body = (await saved).postDataJSON() as { pickup_point: object };
      const status = await page.evaluate(
        async (data) =>
          (
            await fetch("/_p/checkout/shipping", {
              method: "PUT",
              headers: { "content-type": "application/json" },
              body: JSON.stringify(data),
            })
          ).status,
        { ...body, pickup_point: { ...body.pickup_point, id: sent, country: "SK" } },
      );
      expect(status).toBe(200);
    }
    const pay = page.getByRole("radio", { name: /Testovacia platba/ });
    await expect(pay).toBeEnabled();
    await pay.check();
    await expect(pay).toBeChecked();
    await acceptAndPlace(page, "Objednať s povinnosťou platby");
    if (!sent) {
      await expect(page.getByTestId("vat-note")).toContainText("Cena je bez DPH");
      await page.getByRole("button", { name: "Objednať s povinnosťou platby" }).click();
    }
    const token = await fakePay(page, "Pay");
    const placed = (await order(page, SK, token)) as unknown as Snapshot;
    expect(placed.vat_decision.reason).toBe(reason);
    expect(placed.vat_total.amount_minor > 0).toBe(sent !== null);
    await shot(page, "order");
    await page.context().close();
  });
}

interface Papers {
  invoices: { id: string; kind: string; pdf_ready: boolean; total: { amount_minor: number } }[];
  order: { lines: { id: string }[]; total: { amount_minor: number } };
}

test("an exempt order is invoiced at dispatch and a refund credits it without VAT", async ({
  browser,
}) => {
  const buyer = await newPage(browser, "sk-SK");
  const email = `company-papers-${run}@example.test`;
  await toCheckout(buyer, SK, "tricko-oversize", 2);
  await fillSlovakCompany(buyer, email);
  await buyer.getByRole("radio", { name: /Packeta – na adresu/ }).check();
  const pay = buyer.getByRole("radio", { name: /Testovacia platba/ });
  await expect(pay).toBeEnabled();
  await pay.check();
  await acceptAndPlace(buyer, "Objednať s povinnosťou platby");
  await expect(buyer.getByTestId("vat-note")).toContainText("Cena je bez DPH");
  await buyer.getByRole("button", { name: "Objednať s povinnosťou platby" }).click();
  await fakePay(buyer, "Pay");

  const [id, tenant] = sql(
    `SELECT id || '|' || tenant_id FROM orders WHERE email = '${email}'`,
  ).split("|");
  const admin = await signInOwner(browser);
  const { token } = (await (await admin.request.get("/api/auth/token")).json()) as {
    token: string;
  };
  const origin = `http://api.localhost:${process.env.HTTP_PORT ?? "8080"}`;
  const call = async (method: string, path: string, data?: unknown) => {
    const res = await admin.request.fetch(`${origin}/admin/v1/${path}`, {
      method,
      headers: { authorization: `Bearer ${token}`, "x-tenant-id": tenant ?? "" },
      ...(data ? { data } : {}),
    });
    expect(res.ok(), `${method} ${path}: ${await res.text()}`).toBe(true);
    return res;
  };
  const papers = async () => (await (await call("GET", `orders/${id}`)).json()) as Papers;
  expect((await papers()).invoices, "no invoice before dispatch").toEqual([]);

  sql(`INSERT INTO platform.exchange_rates (currency, fixing_date, amount, rate_milli)
       VALUES ('EUR', (now() AT TIME ZONE 'Europe/Prague')::date, 1, 24305)
       ON CONFLICT DO NOTHING`);
  await call("POST", `orders/${id}/shipment`, {});
  await call("POST", `orders/${id}/ship`);
  const ready = async (kind: string) =>
    (await papers()).invoices.find((i) => i.kind === kind && i.pdf_ready);
  await expect.poll(() => ready("invoice"), { timeout: 30_000 }).toBeTruthy();
  const { order: sold } = await papers();
  expect((await ready("invoice"))?.total.amount_minor).toBe(sold.total.amount_minor);

  await call("POST", `orders/${id}/refunds`, {
    lines: [{ order_line_id: sold.lines[0]?.id, quantity: 1 }],
  });
  await expect.poll(() => ready("credit_note"), { timeout: 30_000 }).toBeTruthy();
  expect(
    sql(`SELECT string_agg(concat_ws(' ', kind, document->>'vat_treatment',
                document->'totals'->>'vat_minor',
                document->'customer'->'buyer_company'->>'vat_number'), '|' ORDER BY created_at)
         FROM invoices WHERE order_id = '${id}'`),
  ).toBe("invoice intra_eu_exempt 0 SK2120123451|credit_note intra_eu_exempt 0 SK2120123451");
  for (const kind of ["invoice", "credit_note"]) {
    const doc = await ready(kind);
    const { url } = (await (await call("GET", `invoices/${doc?.id}/pdf`)).json()) as {
      url: string;
    };
    const pdf = await admin.request.get(url);
    expect(pdf.ok()).toBe(true);
    writeFileSync(test.info().outputPath(`${kind}.pdf`), await pdf.body());
  }
});
