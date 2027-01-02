/**
 * A shop nobody pays for closes by itself and opens again with the payment (SHOP-312). It closes
 * the demo shop, so it runs alone.
 */
import { type Browser, expect, type Page, test } from "@playwright/test";
import {
  dockerExec,
  eventually,
  expectAccessible,
  openPage,
  run,
  signInOwner,
  sql,
  tooWide,
} from "../admin/support";
import {
  ACCOUNT,
  acceptAndPlace,
  CZ,
  checkoutOf,
  choosePickupPoint,
  fakePay,
  fillContactAndAddress,
  mail,
  newPage,
  order,
  signInByEmail,
  toCheckout,
} from "./support";

const demo = "(SELECT id FROM platform.tenants WHERE slug = 'demo')";
const shown = process.env.CLOSED_SHOP_SHOTS;
const shot = async (page: Page, name: string) => {
  if (shown) await page.screenshot({ path: `${shown}/${name}.png`, fullPage: true });
};

test.use({ actionTimeout: 15_000, navigationTimeout: 20_000 });

test.beforeAll(() => {
  dockerExec("api", ["/usr/local/bin/api", "admin", "sync-plans"]);
});

test.afterAll(() => {
  sql(`DELETE FROM platform.subscriptions WHERE tenant_id = ${demo};
       UPDATE platform.tenants SET plan = 'standard', trial_ends_at = NULL, lapsed_at = NULL
       WHERE slug = 'demo'`);
});

/** The trial ended 14 days ago, `seconds` from now; the edge forgets what it keeps about the shop. */
function closeIn(seconds: number) {
  sql(`DELETE FROM platform.subscriptions WHERE tenant_id = ${demo};
       UPDATE platform.tenants SET plan = 'trial', lapsed_at = NULL,
         trial_ends_at = now() - interval '14 days' + interval '${seconds} seconds'
       WHERE slug = 'demo';
       SELECT set_config('app.tenant_id', ${demo}::text, true);
       SELECT queue.publish('domain.changed', '{}'::jsonb)`);
}

const status = async (page: Page, url: string) => (await page.request.get(url)).status();

async function atCheckout(browser: Browser, email: string) {
  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-henley");
  await fillContactAndAddress(page, email);
  await choosePickupPoint(page, /Z-BOX Praha 1/);
  await page.getByRole("radio", { name: /Testovací platba/ }).check();
  return page;
}

test("the shop closes at its minute, serves old orders and opens with the payment", async ({
  browser,
}) => {
  test.setTimeout(240_000);
  const admin = await signInOwner(browser);
  const buyer = `closed-paying-${run}@example.test`;
  const paying = await atCheckout(browser, buyer);
  await acceptAndPlace(paying);
  await paying.waitForURL(/\/_p\/fake-pay\//);
  const choosing = await atCheckout(browser, `closed-choosing-${run}@example.test`);

  closeIn(25);
  const visitor = await newPage(browser);
  await eventually(
    async () =>
      (await admin.request.get(`${CZ}/`)).ok() &&
      sql(`SELECT trial_ends_at + interval '14 days' > now() FROM platform.tenants
           WHERE slug = 'demo'`) === "t",
  );
  await admin.goto("/");
  await expect(admin.getByText(/^Your shop closes for customers on /)).toBeVisible();
  await expect
    .poll(() => status(visitor, `${CZ}/`), { timeout: 40_000, message: "closed by time alone" })
    .toBe(503);

  const closed = visitor.getByRole("heading", { name: "Obchod je zavřený", level: 1 });
  const answer = await visitor.goto(`${CZ}/p/tricko-henley`);
  expect(answer?.status()).toBe(503);
  expect(answer?.headers()["retry-after"]).toBe("3600");
  await expect(closed).toBeVisible();
  await expectAccessible(visitor, "closed shop");
  for (const colorScheme of ["light", "dark"] as const)
    for (const width of [390, 1440]) {
      await visitor.emulateMedia({ colorScheme });
      await visitor.setViewportSize({ width, height: 860 });
      expect(await tooWide(visitor)).toEqual([]);
      await shot(visitor, `closed-${colorScheme}-${width}`);
    }
  await expectAccessible(visitor, "closed shop, dark");
  await visitor.getByRole("link", { name: "Obchodní podmínky" }).click();
  await expect(visitor.getByRole("heading", { name: "Obchodní podmínky", level: 1 })).toBeVisible();
  for (const file of ["/sitemap.xml", "/llms.txt"])
    expect(await status(visitor, `${CZ}${file}`), file).toBe(503);
  expect(await status(visitor, `${CZ}/robots.txt`)).toBe(200);

  await choosing.getByRole("radio", { name: /Dobírka/ }).check();
  await expect(
    choosing.getByText("Obchod je teď zavřený a nové objednávky nepřijímá."),
  ).toBeVisible();
  await shot(choosing, "checkout-open-when-closed");

  const token = await fakePay(paying, "Pay");
  await eventually(async () => (await order(paying, CZ, token)).payment.status === "paid");
  await expect(paying.getByRole("heading", { name: /^Objednávka / })).toBeVisible();
  await shot(paying, "order-paid-when-closed");
  const { number } = await order(paying, CZ, token);

  await admin.goto("/orders/new");
  await expect(
    admin.getByText("Your shop is closed for customers.", { exact: false }),
  ).toBeVisible();
  const refused = admin.getByRole("main").getByRole("alert").filter({
    hasText: "takes no new orders",
  });
  await expect(refused.getByRole("link", { name: "See the plans" })).toBeVisible();
  await shot(admin, "admin-new-order");
  await openPage(admin, "Orders");
  await admin.getByRole("link", { name: number, exact: true }).click();
  await admin.getByRole("button", { name: "Create label", exact: true }).first().click();
  const dialog = admin.getByRole("dialog");
  await dialog.getByRole("button", { name: "Create label", exact: true }).click();
  for (const step of ["Mark as shipped", "Mark as delivered"])
    await admin.getByRole("button", { name: step, exact: true }).first().click();
  await eventually(async () => (await order(paying, CZ, token)).status === "delivered");

  await visitor.goto(`${checkoutOf(CZ)}/withdraw`);
  await visitor.getByLabel("Číslo objednávky").fill(number);
  await visitor.getByLabel("E-mail").fill(buyer);
  await visitor.getByRole("button", { name: "Poslat potvrzovací odkaz" }).click();
  await expect(visitor.getByText(/poslali jsme na e-mail potvrzovací odkaz/)).toBeVisible();
  const sent = await mail(buyer, "Potvrďte odstoupení od smlouvy");
  await visitor.goto(/https?:\/\/\S+\/withdraw\?t=[0-9a-f]{64}/.exec(sent.Text)?.[0] ?? "");
  await visitor.getByRole("checkbox", { name: /Henley/ }).check();
  await visitor.getByRole("button", { name: "Pokračovat" }).click();
  await visitor.getByRole("button", { name: "Potvrdit odstoupení" }).click();
  await expect(visitor.getByRole("heading", { name: "Odstoupení přijato" })).toBeVisible();

  const id = sql(`SELECT id FROM orders WHERE email = '${buyer}'`);
  const mine = `${ACCOUNT}/account/orders/${id}`;
  await visitor.goto(`${ACCOUNT}/account?next=${new URL(mine).pathname}`);
  await signInByEmail(visitor, buyer);
  await visitor.waitForURL(mine);
  const again = visitor.getByRole("button", { name: "Objednat znovu" });
  await expect(async () => {
    await visitor.reload();
    await expect(again).toBeEnabled({ timeout: 2_000 });
  }).toPass({ timeout: 20_000 });
  await again.click();
  await expect(visitor.getByRole("alert")).toHaveText(
    "Obchod je teď zavřený a nové objednávky nepřijímá.",
  );
  await shot(visitor, "account-order-again");

  await admin.goto("/billing");
  await expect(admin.getByText(/^It closed on .* opens again at once\.$/)).toBeVisible();
  await expectAccessible(admin, "billing of a closed shop");
  await shot(admin, "admin-billing");
  await admin.getByRole("button", { name: "Choose Launch" }).click();
  await admin.getByRole("button", { name: "Pay", exact: true }).click();
  await expect(admin.getByText("Thank you. Your plan is Launch.")).toBeVisible();
  expect(await status(visitor, `${CZ}/`), "open with the next request").toBe(200);

  await choosing.getByRole("radio", { name: /Testovací platba/ }).check();
  await acceptAndPlace(choosing);
  await fakePay(choosing, "Pay");
  for (const page of [admin, paying, choosing, visitor]) await page.context().close();
});
