import { type Browser, expect, type Page, test } from "@playwright/test";
import { createTenant, expectAccessible, openPage, run, signInByMail, sql } from "../admin/support";
import { tabTo } from "../keyboard";
import {
  ACCOUNT,
  ACCOUNT_SK,
  acceptAndPlace,
  CLEAN_ORDER,
  CZ,
  checkoutOf,
  checkoutReady,
  chooseCashOnDelivery,
  FRESH,
  mail,
  saveAddresses,
  saveContact,
  securityContext,
  startSameOriginCheckout,
  toCheckout,
} from "./support";

const button = (page: Page, name = "Pokračovat přes Google") =>
  page.getByRole("button", { name, exact: true });
const atGoogle = (page: Page) => page.getByRole("heading", { name: "Google (test)" });
const signedInAs = (page: Page) => page.getByTestId("signed-in-as");
const note = (page: Page) => page.getByTestId("google-note");
const emailForm = (page: Page) => page.locator("form").first();

const fresh = async (browser: Browser, locale = "cs-CZ") =>
  (await securityContext(browser, { locale })).newPage();

async function answer(page: Page, account: string, email: string, does = "Continue") {
  await expect(atGoogle(page)).toBeVisible();
  await page.getByLabel("Account", { exact: true }).fill(account);
  await page.getByLabel("Email", { exact: true }).fill(email);
  await page.getByRole("button", { name: does, exact: true }).click();
}

async function linkFor(email: string, subject = "Přihlášení"): Promise<string> {
  const text = (await mail(email, subject)).Text;
  const link = /https?:\/\/\S+\/account\/verify\?token=[0-9a-f]{64}/.exec(text)?.[0];
  if (!link) throw new Error(`no link in ${text}`);
  return link;
}

async function openLink(page: Page, email: string) {
  await page.goto(await linkFor(email));
  await page.getByRole("button", { name: "Přihlásit se" }).click();
  await page.waitForURL((url) => url.pathname !== "/account/verify");
}

test("a new customer connects Google once and then signs in with it, also after a new address", async ({
  browser,
}) => {
  const account = `new-${run}`;
  const email = `google-new-${run}@example.test`;
  const page = await fresh(browser);
  await page.goto(`${ACCOUNT}/account?next=/account/security`);
  await expect(button(page)).toHaveAccessibleDescription(/Poprvé vám ještě pošleme e-mail/);
  await expectAccessible(page, "sign-in with Google");
  await tabTo(page, button(page));
  await page.keyboard.press("Enter");
  await answer(page, account, email);

  await page.waitForURL(`${ACCOUNT}/account?google=confirm&next=%2Faccount%2Fsecurity`);
  await expect(note(page)).toContainText("Ještě jeden krok");
  await expect(note(page)).toBeFocused();
  await expect(signedInAs(page)).toHaveCount(0);
  await expectAccessible(page, "confirm by e-mail");

  await openLink(page, email);
  await page.waitForURL(`${ACCOUNT}/account/security`);
  await expect(page.getByRole("heading", { name: "Přihlášení přes Google" })).toBeVisible();
  await expectAccessible(page, "security with Google");

  const later = await fresh(browser);
  await later.goto(`${ACCOUNT}/account`);
  await button(later).click();
  await answer(later, account, `google-moved-${run}@example.test`);
  await later.waitForURL(`${ACCOUNT}/account`);
  await expect(signedInAs(later)).toContainText(email);
  await later.goto(`${ACCOUNT}/account/security`);
  await expect(later.getByText("Heslo nastavíte do 10 minut")).toBeVisible();

  const remove = later.getByRole("button", { name: "Odebrat Google" });
  await tabTo(later, remove);
  await later.keyboard.press("Enter");
  await expect(later.getByText("Google jsme odebrali")).toBeFocused();
  await expectAccessible(later, "Google removed");
  await later.reload();
  await expect(remove).toHaveCount(0);
  await page.goto(`${ACCOUNT}/account`);
  await expect(emailForm(page), "the other device is signed out").toBeVisible();
  await button(page).click();
  await answer(page, account, email);
  await expect(note(page)).toContainText("Ještě jeden krok");
  await page.context().close();
  await later.context().close();
});

test("an account with that address opens only by its e-mail, in the browser that asked", async ({
  browser,
}) => {
  const email = `google-owner-${run}@example.test`;
  const owner = await fresh(browser);
  await owner.goto(`${ACCOUNT}/account`);
  await emailForm(owner).getByLabel("E-mail").fill(email);
  await owner.getByRole("button", { name: "Poslat přihlašovací odkaz" }).click();
  await expect(owner.getByRole("status")).toContainText(email);
  await openLink(owner, email);
  await expect(signedInAs(owner)).toContainText(email);

  const intruder = await fresh(browser);
  await intruder.goto(`${ACCOUNT}/account`);
  await button(intruder).click();
  await answer(intruder, `intruder-${run}`, email);
  await expect(note(intruder)).toContainText("Ještě jeden krok");
  await intruder.goto(`${ACCOUNT}/account`);
  await expect(signedInAs(intruder)).toHaveCount(0);

  const queued = `SELECT count(*) FROM email_messages WHERE to_email = '${email}' AND status = 'accepted'`;
  await expect.poll(() => sql(queued), { timeout: 20_000 }).toBe("2");
  await openLink(owner, email);
  await owner.goto(`${ACCOUNT}/account/security`);
  await expect(owner.getByRole("heading", { level: 1 })).toHaveText("Heslo a zabezpečení");
  await expect(owner.getByText("Do tohoto účtu se přihlašujete i přes Google.")).toHaveCount(0);

  await intruder.goto(`${ACCOUNT}/account`);
  await button(intruder).click();
  await answer(intruder, `intruder-${run}`, email);
  await expect(note(intruder)).toContainText("Ještě jeden krok");
  for (const page of [owner, intruder]) await page.context().close();
});

test("a refusal, a wrong token and a foreign browser end on the sign-in page", async ({
  browser,
}) => {
  const page = await fresh(browser);
  const email = `google-refused-${run}@example.test`;
  await page.goto(`${ACCOUNT}/account?next=/account/security`);
  for (const does of [
    "Cancel",
    "Continue, token of another issuer",
    "Continue, token for another client",
    "Continue, token of another attempt",
    "Continue, token with a foreign signature",
    "Continue, expired token",
    "Continue, then the token endpoint fails",
  ]) {
    await button(page).click();
    await answer(page, `refused-${run}`, email, does);
    await page.waitForURL(`${ACCOUNT}/account?google=failed&next=%2Faccount%2Fsecurity`);
    await expect(note(page), does).toContainText("se nepodařilo");
    await expect(emailForm(page).getByLabel("E-mail")).toBeEnabled();
  }
  await expectAccessible(page, "failed sign-in with Google");

  let code = "";
  page.on("request", (r) => {
    const url = new URL(r.url());
    if (url.pathname === "/google/return") code = url.searchParams.get("code") ?? "";
  });
  await button(page).click();
  await answer(page, `refused-${run}`, email);
  await expect(note(page)).toContainText("Ještě jeden krok");
  expect(code).toMatch(/^[0-9a-f]{64}$/);
  expect(await page.evaluate(() => navigation.entries().map((e) => e.url))).not.toContainEqual(
    expect.stringContaining("code="),
  );
  const victim = await fresh(browser);
  await victim.goto(`${ACCOUNT}/google/return?code=${code}`);
  await expect(victim).toHaveURL(`${ACCOUNT}/account?google=failed`);
  for (const p of [page, victim]) await p.context().close();
});

test("a checkout goes on after Google, on the shop's address and on its own", async ({
  browser,
}) => {
  const account = `checkout-${run}`;
  const email = `google-checkout-${run}@example.test`;
  const page = await fresh(browser);
  await startSameOriginCheckout(page, FRESH);
  await saveContact(page, `buyer-${run}@example.test`);
  await page.getByRole("button", { name: "Máte účet? Přihlaste se" }).click();
  await page.waitForURL(`${ACCOUNT}/account?next=*`);
  await button(page).click();
  await answer(page, account, email, "Cancel");
  await expect(note(page)).toContainText("se nepodařilo");
  await button(page).click();
  await answer(page, account, email);
  await expect(note(page)).toContainText("Ještě jeden krok");
  await openLink(page, email);
  await page.waitForURL(`${FRESH}/checkout`);
  await expect(page.getByText(`buyer-${run}@example.test`).first()).toBeVisible();
  await saveAddresses(page);
  await checkoutReady(page);
  await chooseCashOnDelivery(page, /PPL – kurýr/, /Testovací platba/);
  await acceptAndPlace(page);
  await page.waitForURL(CLEAN_ORDER);
  await page.goto(`${ACCOUNT}/account`);
  await expect(page.getByTestId("account-orders").getByRole("listitem")).toHaveCount(1);
  await page.context().close();

  const isolated = await fresh(browser);
  await isolated.context().addCookies([{ name: "consent", value: "", url: CZ }]);
  const checkout = checkoutOf(CZ);
  await toCheckout(isolated, CZ, "tricko-basic");
  await isolated.getByRole("navigation").getByRole("link", { name: "Můj účet" }).click();
  await button(isolated).click();
  await answer(isolated, account, email);
  await isolated.waitForURL(`${ACCOUNT}/account`);
  await expect(signedInAs(isolated)).toContainText(email);
  await isolated.goto(`${checkout}/`);
  await expect(isolated.getByText("Tričko Basic").filter({ visible: true }).first()).toBeVisible();
  await isolated.context().close();
});

test("the merchant switches it off, and it speaks the language of the shop", async ({
  browser,
}) => {
  const slovak = await fresh(browser, "sk-SK");
  await slovak.goto(`${ACCOUNT_SK}/account?google=failed`);
  await expect(button(slovak, "Pokračovať cez Google")).toBeVisible();
  await expect(note(slovak)).toContainText("Prihlásenie cez Google sa nepodarilo");
  await slovak.context().close();

  const slug = `google-${run}`;
  const owner = `${slug}@example.test`;
  const { tenant_id } = createTenant(slug, `Google ${run}`, owner);
  sql(
    `UPDATE markets SET locales = '{en}', default_locale = 'en' WHERE tenant_id = '${tenant_id}'`,
  );
  const shopper = await fresh(browser, "en-GB");
  const address = ACCOUNT.replace("demo.", `${slug}.`);
  await shopper.goto(`${address}/account?google=confirm`);
  await expect(button(shopper, "Continue with Google")).toBeVisible();
  await expect(note(shopper)).toContainText("One more step");

  const admin = await signInByMail(browser, owner);
  await openPage(admin, "Settings", "Shop", "Customer sign-in");
  const offer = admin.getByRole("switch", { name: "Offer sign-in with Google" });
  await expect(offer).toBeChecked();
  await expectAccessible(admin, "customer sign-in");
  await offer.press("Space");
  await expect(offer).not.toBeChecked();
  await shopper.goto(`${address}/account`);
  await expect(shopper.getByRole("button", { name: "Email me a sign-in link" })).toBeVisible();
  await expect(button(shopper, "Continue with Google")).toHaveCount(0);
  for (const page of [admin, shopper]) await page.context().close();
});
