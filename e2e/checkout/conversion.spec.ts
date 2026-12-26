import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, run, sql } from "../admin/support";
import {
  acceptAndPlace,
  CZ,
  chooseCashOnDelivery,
  FRESH_HTTPS,
  fillContactAndAddress,
  newPage,
  receiptNumber,
  sameOriginReview,
  securityContext,
  toCheckout,
} from "./support";

const total = (page: Page) => page.getByTestId("checkout-total").innerText();
const openCode = (page: Page) => page.getByText("Mám slevový kód").click();
const codeField = (page: Page) => page.getByRole("textbox", { name: "Slevový kód" });

test("a discount code is entered, refused, applied and removed without losing the form", async ({
  browser,
}) => {
  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-henley");
  const email = `kod-${run}@example.test`;
  await fillContactAndAddress(page, email);
  const full = await total(page);
  await expect(codeField(page), "quiet until asked for").toBeHidden();
  await openCode(page);

  await codeField(page).fill("NEEXISTUJE");
  await codeField(page).press("Enter");
  await expect(codeField(page)).toHaveAccessibleDescription(/Tento kód nelze použít/);
  await expect(codeField(page)).toBeFocused();
  await expectAccessible(page, "refused discount code");

  await codeField(page).fill("vitejte10");
  await page.getByRole("button", { name: "Objednat s povinností platby" }).click();
  await expect(page.getByRole("alert")).toBeVisible();
  expect(await total(page), "a typed code changes nothing by itself").toBe(full);

  await page.getByRole("button", { name: "Uplatnit" }).click();
  const remove = page.getByRole("button", { name: "Odebrat kód VITEJTE10" });
  await expect(remove).toBeFocused();
  await expect(page.getByText("Kód VITEJTE10 je uplatněný.")).toBeVisible();
  await expect(page.getByRole("complementary")).toContainText("Sleva (VITEJTE10)");
  expect(await total(page)).not.toBe(full);
  await expectAccessible(page, "applied discount code");

  await page.keyboard.press("Enter");
  await expect(codeField(page)).toBeFocused();
  expect(await total(page)).toBe(full);
  await expect(page.locator('input[autocomplete="email"]')).toHaveValue(email);
  await expect(page.locator('input[autocomplete="street-address"]')).toHaveValue("Dlouhá 12");
  await page.context().close();
});

test("same-origin checkout: a typed code waits, an applied one reaches the order", async ({
  browser,
}) => {
  const context = await securityContext(browser);
  const page = await context.newPage();
  await sameOriginReview(page, FRESH_HTTPS, `so-kod-${run}@example.test`);
  await openCode(page);
  await codeField(page).fill("vitejte10");
  await page.reload();
  await expect(codeField(page)).toHaveValue("vitejte10");
  await chooseCashOnDelivery(page);
  await page.getByRole("textbox", { name: /^Poznámka/ }).fill("Zvonit dvakrát");
  await page.getByRole("button", { name: "Uplatnit" }).click();
  await expect(page.getByText("Kód VITEJTE10 je uplatněný.")).toBeVisible();
  await expect(page.getByRole("textbox", { name: /^Poznámka/ })).toHaveValue("Zvonit dvakrát");
  await acceptAndPlace(page);
  const number = await receiptNumber(page);
  expect(
    sql(`SELECT coupon_code || '|' || (discount_minor > 0) || '|' || notes FROM orders
         WHERE number = '${number}'`),
  ).toBe("VITEJTE10|true|Zvonit dvakrát");
  await context.close();
});

test("each delivery option says when it arrives, in the shop's own days", async ({ browser }) => {
  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-henley");
  const weekday = "(po|út|st|čt|pá)";
  const dates = new RegExp(
    `Doručení (mezi ${weekday} \\d+\\. \\d+\\. a )?${weekday} \\d+\\. \\d+\\.`,
  );
  await expect(page.locator("label", { hasText: "PPL – kurýr" })).toContainText(dates);
  await expect(page.locator("label", { hasText: "Osobní odběr" })).toContainText("K vyzvednutí");
  await page.context().close();
});
