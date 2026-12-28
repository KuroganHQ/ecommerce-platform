import { expect, type Page, test } from "@playwright/test";
import {
  acceptAndPlace,
  fillContactAndAddress,
  newPage,
  SK,
  toCheckout,
} from "../checkout/support";
import { adminApi, dockerExec, eventually, moreAction, run, signInOwner, sql } from "./support";

const email = `refund-${run}@example.test`;
let admin: Page;
let offer = "";

const atGopay = (method: string, path: string) =>
  dockerExec("mocks", [
    "node",
    "-e",
    `fetch("http://127.0.0.1:4010/gopay/_payments/${path}", { method: "${method}" })
       .then(async (r) => { console.log(await r.text()); if (!r.ok) process.exit(1); })`,
  ]);

test.beforeAll(async ({ browser }) => {
  admin = await signInOwner(browser);
  await expect(admin.getByRole("heading", { name: "Home", level: 1 })).toBeVisible();
  const { items } = await adminApi<{ items: { id: string; code: string }[] }>(
    admin,
    "GET",
    "/markets",
  );
  offer = `/markets/${items.find((m) => m.code === "sk")?.id}/payment-methods/gopay`;
  const settings = { goid: "8123456789", client_id: "1000000001", client_secret: "cs_good" };
  await adminApi(admin, "PUT", "/modules/gopay/account", { settings });
  await adminApi(admin, "POST", "/modules/gopay/check");
  await adminApi(admin, "PUT", "/modules/gopay/enabled", { enabled: true });
  await adminApi(admin, "PUT", offer, { enabled: true });
});

test.afterAll(async () => {
  await adminApi(admin, "PUT", offer, { enabled: false });
  await admin.context().close();
});

test("a refund whose answer is lost goes back once and is confirmed from the order", async ({
  browser,
}) => {
  test.setTimeout(240_000);
  const shopper = await newPage(browser, "sk-SK");
  await toCheckout(shopper, SK, "tricko-oversize", 2);
  await fillContactAndAddress(shopper, email, "Bratislava");
  await shopper.getByRole("radio", { name: /na adresu/ }).check();
  await shopper.getByRole("radio", { name: "GoPay", exact: true }).check();
  await acceptAndPlace(shopper, "Objednať s povinnosťou platby");
  await expect(shopper.getByRole("heading", { name: "GoPay (test)" })).toBeVisible();
  const payment = new URL(shopper.url()).pathname.split("/").at(-1);
  await shopper.getByRole("button", { name: "Pay by card" }).click();
  await shopper.waitForURL(/\/o\/[0-9a-f]{64}$/);
  await shopper.context().close();
  const id = sql(`SELECT id FROM orders WHERE email = '${email}'`);
  await eventually(
    () =>
      sql(`SELECT count(*) FROM invoices WHERE order_id = '${id}' AND pdf_key IS NOT NULL`) === "1",
    90_000,
  );
  atGopay("POST", `${payment}/processed`);
  atGopay("POST", `${payment}/loses-answer`);

  await admin.goto(`/orders/${id}`);
  await moreAction(admin, "Refund");
  const dialog = admin.getByRole("dialog");
  const pieces = dialog.getByRole("spinbutton");
  await pieces.fill("1");
  await dialog.getByRole("button", { name: "Refund", exact: true }).click();
  await expect(dialog.getByRole("status")).toContainText("has not confirmed it yet");
  await expect(dialog.getByRole("button", { name: "Refund", exact: true })).toHaveCount(0);
  await dialog.getByRole("button", { name: "Close", exact: true }).last().click();

  const recorded = () => sql(`SELECT count(*) FROM refunds WHERE order_id = '${id}'`);
  expect(recorded()).toBe("1");
  const refund = admin.locator("#refunds").getByRole("listitem");
  await expect(refund).toHaveCount(1);
  const made = JSON.parse(atGopay("POST", `${payment}/refund-succeeds`)) as { refunds: unknown[] };
  expect(made.refunds).toHaveLength(1);
  const check = refund.getByRole("button", { name: "Check the status" });
  if (await check.isVisible()) await check.click();
  await expect(check).toHaveCount(0, { timeout: 90_000 });
  await expect(refund).toContainText("Credit note");
  expect(recorded()).toBe("1");
});
