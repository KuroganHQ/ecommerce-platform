/**
 * Payment adapters (WP11) against the seeded demo shop (`make up && make seed &&
 * make theme-build`): Stripe through the test simulator (a declined payment, a retry, the
 * success, and a redelivered webhook that changes nothing), bank transfer with the SPAYD and
 * PAY by square QR codes paid by a camt.053 statement uploaded in the admin, a short payment
 * in the exceptions queue, and cash on delivery delivered → collected in cash (rounding) →
 * remitted in the order detail.
 */

import { createHmac } from "node:crypto";
import { expect, type Page, test } from "@playwright/test";
import {
  adminApi,
  adminMoney,
  expectAccessible,
  magicLink,
  moreAction,
  openPage,
  run,
  sql,
  useEnglish,
} from "../admin/support";
import { testContext } from "../rate-client";
import {
  acceptAndPlace,
  CLEAN_ORDER,
  CZ,
  checkoutOf,
  chooseCashOnDelivery,
  choosePickupPoint,
  deferHydration,
  FRESH_SK,
  fillContactAndAddress,
  newPage,
  type OrderModel,
  order,
  SK,
  sameOriginReview,
  toCheckout,
} from "./support";

const port = process.env.HTTP_PORT ?? "8080";
const API = `http://api.localhost:${port}`;
/** The compose default (`STRIPE_WEBHOOK_SECRET`) of the local simulator. */
const WEBHOOK_SECRET = process.env.STRIPE_WEBHOOK_SECRET ?? "whsec_local_simulator_0123456789";
const OWNER = "owner@lnen.example";

/** Places the checkout with `method` and home delivery; returns the order token. */
async function place(page: Page, method: RegExp, placeLabel?: string): Promise<string> {
  await page.getByRole("radio", { name: /na adresu/ }).check();
  await page.getByRole("radio", { name: method }).check();
  await acceptAndPlace(page, placeLabel);
  await page.waitForURL(/\/o\/[0-9a-f]{64}$/);
  return new URL(page.url()).pathname.slice(3);
}

async function payment(page: Page, token: string) {
  return (await (
    await page.request.get(`${checkoutOf(CZ)}/_p/orders/${token}/payment`)
  ).json()) as {
    status: string;
    attempt: { id: string } | null;
  };
}

/** A camt.053 statement with one credit to the demo CZ account. */
function camt053(id: string, amountMinor: number, vs: string): Buffer {
  const amount = (amountMinor / 100).toFixed(2);
  return Buffer.from(`<?xml version="1.0" encoding="UTF-8"?>
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:camt.053.001.02"><BkToCstmrStmt>
<GrpHdr><MsgId>${id}</MsgId><CreDtTm>2026-09-25T18:00:00</CreDtTm></GrpHdr>
<Stmt><Id>${id}</Id><Acct><Id><IBAN>CZ6508000000192000145399</IBAN></Id><Ccy>CZK</Ccy></Acct>
<Ntry><Amt Ccy="CZK">${amount}</Amt><CdtDbtInd>CRDT</CdtDbtInd><Sts>BOOK</Sts>
<BookgDt><Dt>2026-09-25</Dt></BookgDt><AcctSvcrRef>${id}</AcctSvcrRef>
<NtryDtls><TxDtls><RltdPties><Dbtr><Nm>Jana Nováková</Nm></Dbtr></RltdPties>
<RmtInf><Strd><CdtrRefInf><Ref>${vs}</Ref></CdtrRefInf></Strd></RmtInf></TxDtls></NtryDtls>
</Ntry></Stmt></BkToCstmrStmt></Document>`);
}

/** One admin sign-in for the whole file: the auth service rate-limits magic links. */
let admin: Page;

test.beforeAll(async ({ browser }) => {
  const ctx = await testContext(browser);
  admin = await ctx.newPage();
  await useEnglish(admin);
  await admin.goto("/login");
  const since = new Date(Date.now() - 1000);
  await admin.getByLabel("Email").fill(OWNER);
  await admin.getByRole("button", { name: "Email me a sign-in link" }).click();
  await admin.goto(await magicLink(OWNER, since));
  await expect(admin.getByRole("heading", { name: "Home", level: 1 })).toBeVisible();
});

test.afterAll(async () => {
  await admin.context().close();
});

async function uploadStatement(admin: Page, file: Buffer, name: string): Promise<string> {
  await openPage(admin, "Orders", "Bank transactions");
  await admin.getByRole("button", { name: "Import a statement" }).click();
  await admin.getByLabel("Statement file").setInputFiles({
    name,
    mimeType: "application/xml",
    buffer: file,
  });
  await admin.getByRole("button", { name: "Import", exact: true }).click();
  await expect(admin.getByRole("dialog")).toHaveCount(0);
  const report = admin.getByTestId("import-report");
  await expect(report).toBeVisible();
  return (await report.textContent()) ?? "";
}

test("PayU: declined, given up, continued by the same link and paid", async ({ browser }) => {
  test.setTimeout(120_000);
  const key = "0123456789abcdef0123456789abcdef";
  const second = "fedcba9876543210fedcba9876543210";
  const settings = { czk_pos_id: "145227", czk_client_secret: key, czk_second_key: second };
  const { items } = await adminApi<{ items: { id: string; code: string }[] }>(
    admin,
    "GET",
    "/markets",
  );
  const offer = `/markets/${items.find((m) => m.code === "cz")?.id}/payment-methods/payu`;
  await adminApi(admin, "PUT", "/modules/payu/account", { settings });
  await adminApi(admin, "POST", "/modules/payu/check");
  await adminApi(admin, "PUT", "/modules/payu/enabled", { enabled: true });
  await adminApi(admin, "PUT", offer, { enabled: true });

  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-henley");
  await fillContactAndAddress(page, `payu-${run}@example.test`);
  await page.getByRole("radio", { name: /na adresu/ }).check();
  await page.getByRole("radio", { name: "PayU" }).check();
  await acceptAndPlace(page);
  const atPayu = page.getByRole("heading", { name: "PayU (test)" });
  await expect(atPayu).toBeVisible();
  await page.getByRole("button", { name: "Decline" }).click();
  const status = page.getByTestId("payment-status");
  await expect(status).toHaveText("Platba se nezdařila", { timeout: 20_000 });
  await page.getByRole("button", { name: "Zaplatit znovu" }).click();
  await expect(atPayu).toBeVisible();
  const link = page.url();
  await page.getByRole("button", { name: "Back to the shop" }).click();
  await expect(status).toHaveText("Nezaplaceno");
  await expectAccessible(page, "an order to be paid at PayU");
  await page.getByRole("button", { name: "Pokračovat k platbě" }).click();
  await expect(atPayu).toBeVisible();
  expect(page.url()).toBe(link);
  await page.getByRole("button", { name: "Pay", exact: true }).click();
  await expect(status).toHaveText("Zaplaceno", { timeout: 20_000 });
  await adminApi(admin, "PUT", offer, { enabled: false });
});

test("PayPal: left, paid on the way back, refused, then agreed and closed", async ({ browser }) => {
  test.setTimeout(180_000);
  const settings = { client_id: `shop-${run}`, client_secret: "good" };
  const { items } = await adminApi<{ items: { id: string; code: string }[] }>(
    admin,
    "GET",
    "/markets",
  );
  const offer = `/markets/${items.find((m) => m.code === "cz")?.id}/payment-methods/paypal`;
  await adminApi(admin, "PUT", "/modules/paypal/account", { settings });
  await adminApi(admin, "POST", "/modules/paypal/check");
  await adminApi(admin, "PUT", "/modules/paypal/enabled", { enabled: true });
  await adminApi(admin, "PUT", offer, { enabled: true });

  const page = await newPage(browser);
  const status = page.getByTestId("payment-status");
  const atPayPal = page.getByRole("heading", { name: "PayPal (test)" });
  const place = async (name: string) => {
    await toCheckout(page, CZ, "tricko-henley");
    await fillContactAndAddress(page, `${name}-${run}@example.test`);
    await page.getByRole("radio", { name: /na adresu/ }).check();
    await page.getByRole("radio", { name: "PayPal" }).check();
    await acceptAndPlace(page);
    await expect(atPayPal).toBeVisible();
  };

  await place("paypal");
  const link = page.url();
  await page.getByRole("button", { name: "Back to the shop" }).click();
  await expect(status).toHaveText("Nezaplaceno");
  await expectAccessible(page, "an order to be paid at PayPal");
  await page.getByRole("button", { name: "Pokračovat k platbě" }).click();
  await expect(atPayPal).toBeVisible();
  expect(page.url()).toBe(link);
  await page.getByRole("button", { name: "Pay", exact: true }).click();
  await expect(status).toHaveText("Zaplaceno", { timeout: 20_000 });

  await place("paypal-2");
  await page.getByRole("button", { name: "Pay with a card that is refused" }).click();
  await expect(status).toHaveText("Platba se nezdařila", { timeout: 20_000 });
  const order = page.url();
  await page.getByRole("button", { name: "Zaplatit znovu" }).click();
  await expect(atPayPal).toBeVisible();
  await page.getByRole("button", { name: "Pay and close the page" }).click();
  await expect(page.getByText("The shop was told")).toBeVisible();
  await page.goto(order.split("?")[0] ?? order);
  await expect(status).toHaveText("Zaplaceno", { timeout: 40_000 });
  await adminApi(admin, "PUT", offer, { enabled: false });
});

async function offerTatrapay(): Promise<string> {
  const settings = { client_id: "l7demo", client_secret: "good" };
  const { items } = await adminApi<{ items: { id: string; currency: string }[] }>(
    admin,
    "GET",
    "/markets",
  );
  const offer = `/markets/${items.find((m) => m.currency === "EUR")?.id}/payment-methods/tatrapay`;
  await adminApi(admin, "PUT", "/modules/tatrapay/account", { settings });
  await adminApi(admin, "POST", "/modules/tatrapay/check");
  await adminApi(admin, "PUT", "/modules/tatrapay/enabled", { enabled: true });
  await adminApi(admin, "PUT", offer, { enabled: true });
  return offer;
}

test("TatraPay: left at the bank, paid there later, refused, then on its way", async ({
  browser,
}) => {
  test.setTimeout(240_000);
  const offer = await offerTatrapay();
  const page = await newPage(browser, "sk-SK");
  const status = page.getByTestId("payment-status");
  const atBank = page.getByRole("heading", { name: "Tatra banka (test)" });
  const says = (text: RegExp) => expect(page.getByRole("status").filter({ hasText: text }));
  const place = async (name: string) => {
    await toCheckout(page, SK, "tricko-oversize");
    await fillContactAndAddress(page, `${name}-${run}@example.test`, "Bratislava");
    await page.getByRole("radio", { name: /na adresu/ }).check();
    const option = page.getByRole("radio", { name: /TatraPay/ });
    await expect(option).toHaveAccessibleName(/Slovenská sporiteľňa.*Tatra banka/);
    await option.check();
    await acceptAndPlace(page, "Objednať s povinnosťou platby");
    await expect(atBank).toBeVisible();
    return page.url();
  };

  const link = await place("tatrapay");
  await page.goBack();
  await page.goto(link);
  await page.getByRole("button", { name: "Choose a bank and leave" }).click();
  await page.waitForURL(/\/o\/[0-9a-f]{64}$/);
  await says(/Ak ste ju nedokončili, od \d{1,2}:\d{2}/).toBeVisible({ timeout: 90_000 });
  await expect(page.getByRole("button", { name: "Pokračovať k platbe" })).toHaveCount(0);
  await expectAccessible(page, "an order whose payment is at the bank");
  await page.request.post(link, { form: { does: "pay" } });
  await expect(status).toHaveText("Zaplatené", { timeout: 150_000 });

  await place("tatrapay-2");
  await page.getByRole("button", { name: "Refuse" }).click();
  await expect(status).toHaveText("Platba sa nepodarila", { timeout: 90_000 });
  await page.getByRole("button", { name: "Zaplatiť znova" }).click();
  await expect(atBank).toBeVisible();
  const again = page.url();
  await page.getByRole("button", { name: "Pay, the money comes later" }).click();
  await says(/peniaze sú na ceste. Neplaťte, prosím, znova/).toBeVisible({ timeout: 90_000 });
  await expect(page.getByRole("button", { name: /Zaplatiť|Pokračovať/ })).toHaveCount(0);
  await page.request.post(again, { form: { does: "pay" } });
  await expect(status).toHaveText("Zaplatené", { timeout: 150_000 });

  const elsewhere = await newPage(browser, "sk-SK");
  await elsewhere.goto(`${checkoutOf(SK)}/payment-return${new URL(link).search}`);
  await expect(elsewhere.getByRole("heading", { name: "Overujeme vašu platbu" })).toBeVisible();
  await expect(elsewhere.getByText("odkaz v e-maile")).toBeVisible();
  await expectAccessible(elsewhere, "back from the bank in another browser");
  await adminApi(admin, "PUT", offer, { enabled: false });
});

test("TatraPay with the checkout on the shop's own address: back at the order, also past the deadline", async ({
  browser,
}) => {
  test.setTimeout(240_000);
  const offer = await offerTatrapay();
  const page = await newPage(browser, "sk-SK");
  const email = `tatrapay-own-${run}@example.test`;
  await sameOriginReview(page, FRESH_SK, email, "tricko-oversize");
  await chooseCashOnDelivery(page, /na adresu/, /TatraPay/);
  await acceptAndPlace(page, "Objednať s povinnosťou platby");
  await page.waitForURL(CLEAN_ORDER);
  const order = page.url();
  await page.getByRole("button", { name: "Pokračovať k platbe" }).click();
  await expect(page.getByRole("heading", { name: "Tatra banka (test)" })).toBeVisible();
  const link = page.url();
  await page.getByRole("button", { name: "Pay, the money comes later" }).click();
  await page.waitForURL(order);
  const accepted = page.getByRole("status").filter({ hasText: /peniaze sú na ceste/ });
  await expect(accepted).toBeVisible({ timeout: 90_000 });
  sql(
    `UPDATE orders SET payment_expires_at = now() - interval '1 minute' WHERE email = '${email}'`,
  );
  await page.reload();
  await expect(accepted).toBeVisible();
  await expectAccessible(page, "money on its way past the deadline");

  const elsewhere = await newPage(browser, "sk-SK");
  await elsewhere.goto(`${FRESH_SK}/payment-return${new URL(link).search}`);
  await expect(elsewhere.getByRole("heading", { name: "Overujeme vašu platbu" })).toBeVisible();
  await expectAccessible(elsewhere, "back from the bank on the shop's own address");

  await page.request.post(link, { form: { does: "pay" } });
  await expect(page.getByTestId("payment-status")).toHaveText("Zaplatené", { timeout: 150_000 });
  await adminApi(admin, "PUT", offer, { enabled: false });
});

test("Besteron: declined, continued by the same link, on its way from the bank, then paid", async ({
  browser,
}) => {
  test.setTimeout(240_000);
  const settings = {
    client_id: "123456",
    payment_key: "demo-payment-key",
    api_key: "demo-api-key",
    methods: "TATRSKBX,GIBACZPX,CARD",
  };
  const { items } = await adminApi<{ items: { id: string; code: string }[] }>(
    admin,
    "GET",
    "/markets",
  );
  const offer = `/markets/${items.find((m) => m.code === "cz")?.id}/payment-methods/besteron`;
  await adminApi(admin, "PUT", "/modules/besteron/account", { settings });
  await adminApi(admin, "POST", "/modules/besteron/check");
  await adminApi(admin, "PUT", "/modules/besteron/enabled", { enabled: true });
  await adminApi(admin, "PUT", offer, { enabled: true });

  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-henley");
  await fillContactAndAddress(page, `besteron-${run}@example.test`);
  await page.getByRole("radio", { name: /na adresu/ }).check();
  const option = page.getByRole("radio", { name: /Besteron/ });
  await expect(option).toHaveAccessibleName(/Česká spořitelna/);
  await expect(option).not.toHaveAccessibleName(/Tatra banka/);
  await option.check();
  await acceptAndPlace(page);
  const atBesteron = page.getByRole("heading", { name: "Besteron (test)" });
  await expect(atBesteron).toBeVisible();
  await page.getByRole("button", { name: "Decline" }).click();
  await page.waitForURL(/\/o\/[0-9a-f]{64}$/);
  const status = page.getByTestId("payment-status");
  await expect(status).toHaveText("Platba se nezdařila", { timeout: 90_000 });
  await page.getByRole("button", { name: "Zaplatit znovu" }).click();
  await expect(atBesteron).toBeVisible();
  const link = page.url();
  await page.getByRole("button", { name: "Back to the shop" }).click();
  await page.getByRole("button", { name: "Pokračovat k platbě" }).click();
  await expect(atBesteron).toBeVisible();
  expect(page.url()).toBe(link);
  await page.getByLabel("Method").selectOption("GIBACZPX");
  await page.getByRole("button", { name: "Go to the bank" }).click();
  await page.getByRole("button", { name: "Back to the shop" }).click();
  await expect(
    page.getByRole("status").filter({ hasText: /peníze jsou na cestě. Neplaťte prosím znovu/ }),
  ).toBeVisible({ timeout: 90_000 });
  await expect(page.getByRole("button", { name: /Zaplatit|Pokračovat/ })).toHaveCount(0);
  await expectAccessible(page, "an order whose money comes from Besteron");
  await page.request.post(link, { form: { does: "pay", method: "GIBACZPX" } });
  await expect(status).toHaveText("Zaplaceno", { timeout: 150_000 });
  await adminApi(admin, "PUT", offer, { enabled: false });
});

test("GoPay: declined, a QR code and the same link again, paid later from a bank", async ({
  browser,
}) => {
  test.setTimeout(300_000);
  const settings = { goid: "8123456789", client_id: "1000000001", client_secret: "cs_good" };
  const { items } = await adminApi<{ items: { id: string; code: string }[] }>(
    admin,
    "GET",
    "/markets",
  );
  const offer = `/markets/${items.find((m) => m.code === "cz")?.id}/payment-methods/gopay`;
  await adminApi(admin, "PUT", "/modules/gopay/account", { settings });
  await adminApi(admin, "POST", "/modules/gopay/check");
  await adminApi(admin, "PUT", "/modules/gopay/enabled", { enabled: true });
  await adminApi(admin, "PUT", offer, { enabled: true });

  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-henley");
  await fillContactAndAddress(page, `gopay-${run}@example.test`);
  await page.getByRole("radio", { name: /na adresu/ }).check();
  await page.getByRole("radio", { name: "GoPay", exact: true }).check();
  await acceptAndPlace(page);
  const atGopay = page.getByRole("heading", { name: "GoPay (test)" });
  await expect(atGopay).toBeVisible();
  await page.getByRole("button", { name: "Decline" }).click();
  await page.waitForURL(/\/o\/[0-9a-f]{64}$/);
  const status = page.getByTestId("payment-status");
  await expect(status).toHaveText("Platba se nezdařila", { timeout: 90_000 });

  const asks = page.waitForRequest(
    (r) => r.isNavigationRequest() && r.url().includes("/gopay/gw/"),
  );
  await page.getByRole("button", { name: "Zaplatit znovu" }).click();
  expect((await (await asks).allHeaders()).referer).toBe(`${checkoutOf(CZ)}/`);
  await expect(atGopay).toBeVisible();
  const link = page.url();
  await page.getByRole("button", { name: "Show a QR code" }).click();
  await page.getByRole("button", { name: "Pokračovat k platbě" }).click();
  await expect(atGopay).toBeVisible();
  expect(page.url()).toBe(link);
  await page.getByRole("button", { name: "Pay from a bank, the money comes later" }).click();
  await expect(
    page.getByRole("status").filter({ hasText: /Platba může v bance ještě probíhat/ }),
  ).toBeVisible({ timeout: 90_000 });
  await expectAccessible(page, "an order being paid at GoPay");
  await page.request.post(link, { form: { does: "card" } });
  await expect(status).toHaveText("Zaplaceno", { timeout: 150_000 });
  await adminApi(admin, "PUT", offer, { enabled: false });
});

test("Stripe simulator: declined, retried, paid; a redelivered event changes nothing", async ({
  browser,
}) => {
  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-henley");
  await fillContactAndAddress(page, `stripe-${run}@example.test`);
  const token = await place(page, /Online platba.*Platba kartou, Apple Pay, Google Pay/);

  const simulator = page.getByRole("region", { name: "Stripe – testovací simulátor" });
  await expect(simulator).toBeVisible();
  await expectAccessible(page, "stripe simulator");
  await page.route("**/payment-attempts/*/init", (route) =>
    route.fulfill({ json: { action: { type: "none" } } }),
  );
  await page.reload();
  await expect(
    page.getByRole("status").filter({ hasText: "Banka platbu potvrzuje" }),
  ).toBeVisible();
  await expect(simulator).toHaveCount(0);
  await expect(page.getByRole("button", { name: /Zaplatit|Pokračovat/ })).toHaveCount(0);
  await page.unroute("**/payment-attempts/*/init");
  for (const [status, code, said] of [
    [409, "attempt_not_pending", []],
    [503, "unavailable", [/^Platbu se nepodařilo načíst\..*Neobjednávejte/]],
  ] as const) {
    await page.route("**/payment-attempts/*/init", (r) => r.fulfill({ status, json: { code } }));
    const answered = page.waitForResponse((r) => r.url().endsWith("/init"));
    await page.reload();
    await answered;
    await expect(page.getByRole("alert")).toHaveText([...said]);
    await page.unroute("**/payment-attempts/*/init");
  }
  const own = page.url();
  for (const back of ["?returned=1&redirect_status=succeeded", "?redirect_status=a_new_word", ""]) {
    await page.goto(own + back);
    await expect(simulator).toBeVisible();
    await expect(page.getByText("Banka platbu potvrzuje")).toHaveCount(0);
  }
  await page.route("**/payment", async (route) => {
    const response = await route.fetch();
    const json = { ...(await response.json()), checking_until: "2030-01-01T00:00:00Z" };
    await route.fulfill({ response, json });
  });
  await expect(
    page.getByRole("status").filter({ hasText: "Čas na zaplacení vypršel. Zjišťujeme" }),
  ).toContainText("Neplaťte znovu");
  await expect(simulator).toHaveCount(0);
  await expect(page.getByRole("button", { name: /Zaplatit|Pokračovat/ })).toHaveCount(0);
  await expectAccessible(page, "the time to pay is over");
  await page.unroute("**/payment");
  await expect(simulator).toBeVisible();
  await simulator.getByRole("button", { name: "Simulovat zamítnutou platbu" }).click();
  // The event goes through the webhook receiver and the worker; the page polls.
  await expect(page.getByTestId("payment-status")).toHaveText("Platba se nezdařila", {
    timeout: 20_000,
  });
  const release = await deferHydration(page);
  try {
    await page.reload({ waitUntil: "commit" });
    await expect(page.getByRole("button", { name: "Zaplatit znovu" })).toBeVisible();
    await expect(page.getByRole("button", { name: "Zaplatit znovu" })).toBeDisabled();
  } finally {
    release();
  }
  await page.getByRole("button", { name: "Zaplatit znovu" }).click();
  await expect(simulator).toBeVisible();
  await simulator.getByRole("button", { name: "Simulovat úspěšnou platbu" }).click();
  await expect(page.getByTestId("payment-status")).toHaveText("Zaplaceno", { timeout: 20_000 });
  await expect(page.getByTestId("payment-method")).toHaveText("Platba kartou");
  await page.reload();
  await expect(page.getByTestId("order-status")).toHaveText("Potvrzená");

  // Stripe redelivers: the same event id, correctly signed, is stored once and ignored.
  const attempt = (await payment(page, token)).attempt?.id ?? "";
  const body = JSON.stringify({
    id: `evt_sim_${attempt.replaceAll("-", "")}_succeeded`,
    object: "event",
    type: "payment_intent.succeeded",
    livemode: false,
    data: { object: {} },
  });
  const t = Math.floor(Date.now() / 1000);
  const sig = createHmac("sha256", WEBHOOK_SECRET).update(`${t}.${body}`).digest("hex");
  const res = await page.request.post(`${API}/webhooks/stripe`, {
    headers: { "content-type": "application/json", "stripe-signature": `t=${t},v1=${sig}` },
    data: body,
  });
  expect(res.status()).toBe(200);
  expect(await res.json()).toEqual({ received: true, new: false });
  const forged = await page.request.post(`${API}/webhooks/stripe`, {
    headers: {
      "content-type": "application/json",
      "stripe-signature": `t=${t},v1=${"0".repeat(64)}`,
    },
    data: body,
  });
  expect(forged.status()).toBe(401);
  const o: OrderModel = await order(page, CZ, token);
  expect(o.payment.status).toBe("paid");
  await page.context().close();
});

test("bank transfer: SPAYD QR, a camt.053 upload pays it, a short payment waits in the queue", async ({
  browser,
}) => {
  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-henley");
  await fillContactAndAddress(page, `prevod-${run}@example.test`);
  const token = await place(page, /Bankovní převod/);
  const bank = page.getByTestId("bank-transfer");
  await expect(bank).toBeVisible();
  const o = await order(page, CZ, token);
  await expect(bank.getByTestId("order.bank_vs")).toHaveText(o.number);
  await expect(bank.getByTestId("order.bank_account")).toContainText("CZ6508000000192000145399");
  await expect(bank.getByTestId("bank-qr")).toHaveAttribute("data-qr-kind", "spayd");
  await expect(bank.locator("svg[role=img]")).toBeVisible();
  await expect(page.getByTestId("payment-status")).toHaveText("Nezaplaceno");
  await expectAccessible(page, "bank transfer instructions");

  // A second order is paid 100 Kč short.
  const short = await newPage(browser);
  await toCheckout(short, CZ, "tricko-henley");
  await fillContactAndAddress(short, `kratce-${run}@example.test`);
  const shortToken = await place(short, /Bankovní převod/);
  const s = await order(short, CZ, shortToken);

  const paid = await uploadStatement(
    admin,
    camt053(`E2E-${run}-1`, o.total.amount_minor, o.number),
    "statement.xml",
  );
  expect(paid).toContain("1 matched");
  // The same statement again: nothing new (A25).
  const again = await uploadStatement(
    admin,
    camt053(`E2E-${run}-1`, o.total.amount_minor, o.number),
    "statement.xml",
  );
  expect(again).toContain("0 new, 1 already imported");
  await page.reload();
  await expect(page.getByTestId("payment-status")).toHaveText("Zaplaceno");
  await expect(page.getByTestId("order-status")).toHaveText("Potvrzená");
  await expect(page.getByTestId("bank-transfer")).toHaveCount(0);

  const partial = await uploadStatement(
    admin,
    camt053(`E2E-${run}-2`, s.total.amount_minor - 10_000, s.number),
    "short.xml",
  );
  expect(partial).toContain("0 matched, 1 to resolve");
  await openPage(admin, "Orders", "Payment exceptions");
  const row = admin.getByTestId("bank-tx").filter({ hasText: s.number });
  await expect(row).toContainText("Partial payment");
  await expectAccessible(admin, "payment exceptions");
  await row.getByRole("button", { name: "Accept, write off CZK 100.00" }).click();
  const accept = admin.getByRole("dialog");
  await expect(accept).toContainText(/fully paid \(CZK.+\)\. The missing CZK\s100\.00/);
  await expectAccessible(admin, "accept a short payment");
  await accept.getByRole("button", { name: "Accept, write off CZK 100.00" }).click();
  await expect(row).toHaveCount(0);
  await openPage(admin, "Orders");
  await admin.getByRole("link", { name: s.number, exact: true }).click();
  const came = adminMoney({ ...s.total, amount_minor: s.total.amount_minor - 10_000 });
  const story = admin.getByRole("listitem").filter({ hasText: `Paid ${came}` });
  await expect(story).toContainText(`Paid ${came}: Bank transfer`);
  await expect(story).toContainText("CZK 100.00 shortfall accepted");
  await short.context().close();
  await page.context().close();
});

test("SK bank transfer shows a PAY by square QR code", async ({ browser }) => {
  const page = await newPage(browser, "sk-SK");
  await toCheckout(page, SK, "tricko-oversize");
  await fillContactAndAddress(page, `sk-prevod-${run}@example.test`, "Bratislava");
  await place(page, /Bankový prevod/, "Objednať s povinnosťou platby");
  const bank = page.getByTestId("bank-transfer");
  await expect(bank.getByTestId("bank-qr")).toHaveAttribute("data-qr-kind", "pay_by_square");
  await expect(bank.getByTestId("order.bank_account")).toContainText("SK9611000000002918599669");
  await expect(bank.getByTestId("order.bank_amount")).toContainText("€");
  await page.context().close();
});

test("COD: delivered, collected in cash with rounding, remitted", async ({ browser }) => {
  const page = await newPage(browser);
  // The seeded sale (20 % on hoodies) and VITEJTE10 give a total in haléře, so cash rounds.
  await toCheckout(page, CZ, "mikina-crew", 1, "VITEJTE10");
  await fillContactAndAddress(page, `dobirka-${run}@example.test`);
  await choosePickupPoint(page, /Z-BOX Praha 1/);
  await page.getByRole("radio", { name: /Dobírka/ }).check();
  await acceptAndPlace(page);
  await page.waitForURL(/\/o\/[0-9a-f]{64}$/);
  const token = new URL(page.url()).pathname.slice(3);
  const o = await order(page, CZ, token);
  expect(o.status).toBe("confirmed");
  expect(o.total.amount_minor % 100).not.toBe(0);

  await openPage(admin, "Orders");
  await admin.getByRole("link", { name: o.number, exact: true }).click();
  await expect(admin.getByText("Pays on delivery").first()).toBeVisible();
  await moreAction(admin, "Mark as delivered");
  await expect(admin.getByTestId("cod-state")).toHaveText("Payment not recorded");
  await admin.getByRole("button", { name: "Mark as paid", exact: true }).click();
  const dialog = admin.getByRole("dialog");
  await dialog.getByLabel("How the customer paid").selectOption("cash");
  await dialog.getByLabel("Who has the money").selectOption("carrier");
  await dialog.getByRole("button", { name: "Mark as paid", exact: true }).click();
  await expect(admin.getByTestId("cod-state")).toHaveText("With the carrier");
  const rounded = Math.floor((o.total.amount_minor + 50) / 100) * 100;
  const after = await order(page, CZ, token);
  expect(after.total.amount_minor).toBe(rounded);
  expect(after.payment.status).toBe("paid");
  await expect(admin.getByRole("term").filter({ hasText: /^Rounding$/ })).toBeVisible();
  await admin.getByRole("button", { name: "Confirm payout", exact: true }).click();
  await dialog.getByLabel("Payout reference (optional)").fill(`PAYOUT-${run}`);
  await dialog.getByRole("button", { name: "Confirm payout", exact: true }).click();
  await expect(admin.getByTestId("cod-state")).toHaveText("Paid out to you");
  await expect(admin.getByText(`PAYOUT-${run}`)).toBeVisible();
  await expectAccessible(admin, "admin COD");
  await page.context().close();
});
