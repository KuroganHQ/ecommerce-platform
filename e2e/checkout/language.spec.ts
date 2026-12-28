import { type Browser, expect, type Page, test } from "@playwright/test";
import { hydrated } from "../storefront/support";
import {
  acceptAndPlace,
  addLine,
  checkoutOf,
  checkoutReady,
  chooseCashOnDelivery,
  detailsForm,
  FRESH,
  FRESH_SK,
  fillContactAndAddress,
  mail,
  newPage,
  restartButton,
  SK,
  saveAddresses,
  saveContact,
} from "./support";

const TO_ADDRESS = /(Packeta|Zásilkovna) – na adresu/;
const run = Date.now().toString(36);
const language = (page: Page) => page.locator("html").getAttribute("lang");

async function startFromDrawer(browser: Browser, product: string, checkout: string): Promise<Page> {
  const page = await newPage(browser);
  await page.context().addCookies([{ name: "consent", value: "", url: product }]);
  await page.goto(product);
  expect(await language(page)).toBe("cs");
  await addLine(page, new URL(product).origin, "tricko-oversize");
  await page.reload();
  await hydrated(page);
  await page.getByRole("button", { name: "Košík, položek: 1" }).click();
  const drawer = page.getByRole("dialog", { name: /Košík/ });
  await drawer.getByRole("button", { name: "K pokladně" }).click();
  await page.waitForURL(checkout);
  await checkoutReady(page);
  expect(await language(page)).toBe("cs");
  return page;
}

async function placeAndOpenMail(
  browser: Browser,
  page: Page,
  email: string,
  shipping: RegExp,
  query: string,
) {
  await chooseCashOnDelivery(page, shipping);
  await acceptAndPlace(page);
  await page.waitForURL(/\/o\//);
  expect(await language(page)).toBe("cs");
  await page.context().close();

  const link =
    /https?:\/\/\S+\/o\/\S+/.exec((await mail(email, "Potvrzení objednávky")).Text)?.[0] ?? "";
  expect(link.replace(/.*\/o\/[0-9a-f]{64}/, "")).toBe(query);
  const elsewhere = await newPage(browser, "sk-SK");
  await elsewhere.goto(link);
  await expect(elsewhere.getByTestId("order-status")).toBeVisible();
  expect(await language(elsewhere)).toBe("cs");
  await elsewhere.context().close();
}

test("a Czech page of the Slovak shop leads to a Czech checkout, order and e-mail", async ({
  browser,
}) => {
  const email = `jazyk-${run}@example.test`;
  const page = await startFromDrawer(
    browser,
    `${FRESH_SK}/cs/p/tricko-oversize`,
    `${FRESH_SK}/checkout`,
  );
  await page.context().clearCookies({ name: "__Host-Http-cart" });
  await page.reload();
  await restartButton(page).click();
  await expect(detailsForm(page, "contact")).toBeVisible();
  expect(await language(page), "after a restart").toBe("cs");
  await saveContact(page, email);
  await saveAddresses(page);
  await checkoutReady(page);
  await placeAndOpenMail(browser, page, email, TO_ADDRESS, "?lang=cs");
});

test("so it does on the separate checkout address", async ({ browser }) => {
  const email = `jazyk-pokladna-${run}@example.test`;
  const page = await startFromDrawer(browser, `${SK}/cs/p/tricko-oversize`, `${checkoutOf(SK)}/`);
  await fillContactAndAddress(page, email, "Bratislava");
  await placeAndOpenMail(browser, page, email, TO_ADDRESS, "?lang=cs");
});

test("a shop with one language keeps none and its order link names none", async ({ browser }) => {
  const email = `jeden-jazyk-${run}@example.test`;
  const page = await startFromDrawer(browser, `${FRESH}/p/tricko-oversize`, `${FRESH}/checkout`);
  expect((await page.context().cookies()).map((c) => c.name)).not.toContain("__Host-Http-lang");
  await saveContact(page, email);
  await saveAddresses(page);
  await checkoutReady(page);
  await placeAndOpenMail(browser, page, email, /PPL – kurýr/, "");
});
