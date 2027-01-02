import { expect, type Page, test } from "@playwright/test";
import { admin, type Json, market } from "./mock-shop.ts";

const slovakShop = {
  ...market,
  code: "sk",
  name: "Slovensko",
  currency: "EUR",
  country_codes: ["CZ", "SK"],
  default_locale: "sk",
  locales: ["sk"],
};
const blankCompany = {
  company_name: "",
  company_id: "",
  street: "",
  city: "",
  postal_code: "",
  country: "",
  email: "",
  phone: "",
  registry: "",
  returns_address: "",
};

async function shopOf(page: Page, markets: Promise<unknown> = Promise.resolve()) {
  const reply = (json: Json, status = 200) => ({ status, json });
  await admin(page, {
    answer: async (path) => {
      if (path === "GET /admin/v1/markets") {
        await markets;
        return reply({ items: [slovakShop], shop_url: null });
      }
      if (path === "GET /admin/v1/legal-entity") return reply(blankCompany);
      if (path === "GET /admin/v1/go-live") return reply({ ready: false, checks: [] });
      return undefined;
    },
  });
}

for (const [path, label] of [
  ["/settings/tax", "Country of establishment"],
  ["/content/legal", "Country"],
] as const) {
  test(`${path} starts with the country the shop was created in`, async ({ page }) => {
    await shopOf(page);
    await page.goto(path);
    await expect(page.getByLabel(label, { exact: true })).toHaveValue("SK");
  });

  test(`${path} shows the form once its country is known`, async ({ page }) => {
    let arrive = () => {};
    await shopOf(
      page,
      new Promise<void>((done) => {
        arrive = done;
      }),
    );
    const filled = page.waitForResponse(/\/(tax-profile|legal-entity)$/);
    await page.goto(path);
    await filled;
    await expect(page.getByRole("status").filter({ hasText: "Loading" }).first()).toBeVisible();
    await expect(page.getByLabel(label, { exact: true })).toHaveCount(0);
    arrive();
    await expect(page.getByLabel(label, { exact: true })).toHaveValue("SK");
  });
}

test("a language ticked before the shop's own is known stays ticked", async ({ page }) => {
  let arrive = () => {};
  await shopOf(
    page,
    new Promise<void>((done) => {
      arrive = done;
    }),
  );
  await page.goto("/content/legal");
  const english = page.getByRole("checkbox", { name: "English" });
  await page.getByText("English", { exact: true }).click();
  arrive();
  await expect(page.getByLabel("Country", { exact: true })).toHaveValue("SK");
  await expect(english).toBeChecked();
});
