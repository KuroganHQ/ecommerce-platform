import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, run, sql } from "../admin/support";
import { tabTo } from "../keyboard";
import {
  acceptAndPlace,
  CZ,
  checkoutReady,
  chooseCashOnDelivery,
  FRESH_HTTPS,
  fillContactAndAddress,
  newPage,
  receiptNumber,
  sameOriginReview,
  saveAddresses,
  saveContact,
  securityContext,
  startSameOriginCheckout,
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

  const order = page.getByRole("button", { name: "Objednat s povinností platby" });
  await order.click();
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(order, "a refused code is not what blocks the order").toBeFocused();

  await codeField(page).fill("vitejte10");
  await order.click();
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

test("same-origin checkout: an applied code reaches the order", async ({ browser }) => {
  const context = await securityContext(browser);
  const page = await context.newPage();
  await sameOriginReview(page, FRESH_HTTPS, `so-kod-${run}@example.test`);
  await openCode(page);
  await codeField(page).fill("vitejte10");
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
  const dates = /Doručení mezi (po|út|st|čt|pá)\s\d+\.\s\d+\. a (po|út|st|čt|pá)\s\d+\.\s\d+\./;
  await expect(page.locator("label", { hasText: "PPL – kurýr" })).toContainText(dates);
  await expect(page.locator("label", { hasText: "Osobní odběr" })).toContainText(
    /K vyzvednutí: (pondělí|úterý|středa|čtvrtek|pátek)\s\d+\.\s\d+\./,
  );
  await page.context().close();
});

const PHONE = { width: 390, height: 844 };
const bar = (page: Page) => page.locator("[data-summary-bar]");

async function expectBar(page: Page, step: string) {
  await expect(bar(page), step).toBeInViewport();
  await expect(bar(page).getByTestId("bar-total"), step).toHaveText(/\d+,\d{2}\sKč$/);
  await expectAccessible(page, step);
  await page.evaluate(() => window.scrollTo(0, document.body.scrollHeight));
  await expect(bar(page), `${step}, scrolled to the end`).toBeInViewport();
}

async function expectNothingFocusedUnderBar(page: Page, key: "Tab" | "Shift+Tab") {
  for (let i = 0; i < 45; i++) {
    await page.keyboard.press(key);
    const hidden = await page.evaluate(() => {
      const el = document.activeElement;
      const top = document.querySelector("[data-summary-bar]");
      if (!el || !top || el === document.body || top.contains(el)) return null;
      const box = (el.closest("label, [role=group]") ?? el).getBoundingClientRect();
      const edge = top.getBoundingClientRect();
      return box.bottom > edge.top && box.top < edge.bottom - 1 ? el.outerHTML : null;
    });
    expect(hidden, `${key} ${i}: focus stays clear of the bar`).toBeNull();
  }
}

test("on a phone the total and the items are in sight at every step", async ({ browser }) => {
  const context = await securityContext(browser, { viewport: PHONE });
  const page = await context.newPage();
  await startSameOriginCheckout(page, FRESH_HTTPS, "tricko-henley");
  await checkoutReady(page);
  await expectBar(page, "contact");
  await saveContact(page, `so-lista-${run}@example.test`);
  await checkoutReady(page);
  await expectBar(page, "addresses");
  await saveAddresses(page);
  await checkoutReady(page);
  await expectBar(page, "review");

  const items = bar(page).getByRole("listitem");
  await expect(items).toBeHidden();
  await tabTo(page, bar(page).locator("summary"));
  await page.keyboard.press("Enter");
  await expect(items).toContainText("Tričko Henley");
  await page.keyboard.press("Escape");
  await expect(items).toBeHidden();
  await page.keyboard.press("Enter");
  await expectNothingFocusedUnderBar(page, "Tab");
  await expect(items, "moving on closes it").toBeHidden();
  await expectNothingFocusedUnderBar(page, "Shift+Tab");
  await context.close();
});

test("the isolated checkout shows the bar on a phone only, with the discounted total", async ({
  browser,
}) => {
  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-henley");
  await expect(bar(page)).toBeHidden();
  await page.setViewportSize(PHONE);
  await expectBar(page, "isolated checkout");
  await openCode(page);
  await codeField(page).fill("vitejte10");
  await codeField(page).press("Enter");
  await expect(page.getByText("Kód VITEJTE10 je uplatněný.")).toBeVisible();
  await expect(bar(page).getByTestId("bar-total")).toContainText(await total(page));
  await page.getByRole("button", { name: "Objednat s povinností platby" }).click();
  await expect(page.locator('input[autocomplete="email"]')).toBeFocused();
  await expect(page.locator('input[autocomplete="email"]')).toBeInViewport({ ratio: 1 });
  await expect(page.locator('input[autocomplete="name"]')).toHaveAccessibleDescription(
    "Vyplňte jméno a příjmení.",
  );
  await page.context().close();
});
