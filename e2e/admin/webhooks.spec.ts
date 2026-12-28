/**
 * WP14 acceptance: an owner adds a webhook, copies the one-time signing secret, and the worker
 * delivers signed events to the mock receiver; a failing receiver shows up as a retrying
 * delivery (HTTP 500) in the log, and a succeeded delivery can be redelivered.
 */

import {
  type APIRequestContext,
  type BrowserContext,
  expect,
  type Page,
  test,
} from "@playwright/test";
import { testContext } from "../rate-client";
import {
  createTenant,
  expectAccessible,
  magicLink,
  openPage,
  run,
  sql,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const port = process.env.HTTP_PORT ?? "8080";
const MOCKS = `http://mocks.localhost:${port}`;
const owner = `webhooks-${run}@example.test`;
const bucket = `wh-${run}`;
// The worker reaches the mock by its compose service name.
const endpoint = `http://mocks:4010/webhooks/${bucket}`;

interface Received {
  event: string | null;
  webhook_id: string | null;
  signature_valid: boolean | null;
}

let context: BrowserContext;
let page: Page;
let secret = "";

async function received(request: APIRequestContext): Promise<Received[]> {
  const res = await request.get(`${MOCKS}/webhooks/${bucket}`);
  expect(res.ok()).toBe(true);
  return ((await res.json()) as { deliveries: Received[] }).deliveries;
}

async function configure(request: APIRequestContext, config: Record<string, unknown>) {
  const res = await request.put(`${MOCKS}/webhooks/${bucket}/config`, { data: config });
  expect(res.ok()).toBe(true);
}

/** A draft product is enough to publish `product.created`. */
async function createProduct(name: string) {
  await page.goto("/products/new");
  await expect(page.getByRole("heading", { name: "New product" })).toBeVisible();
  await page.getByLabel("Name *").fill(name);
  await page.getByRole("button", { name: "Create draft" }).click();
  await expect(page.getByText("Product created")).toBeVisible();
}

async function openWebhooks() {
  await openPage(page, "Settings", "Integrations", "Webhooks");
  await expect(page.getByRole("heading", { name: "Webhooks", level: 1 })).toBeVisible();
}

/** Refreshes the delivery log until a row matches. */
async function expectDelivery(row: RegExp) {
  const log = page.getByRole("table", { name: "Delivery log" });
  await expect(async () => {
    await page.getByRole("button", { name: "Refresh" }).click();
    await expect(log.getByRole("row", { name: row }).first()).toBeVisible({ timeout: 2_000 });
  }).toPass({ timeout: 60_000 });
}

test.beforeAll(async ({ browser, request }) => {
  createTenant(`wh-${run}`, `Webhooks ${run}`, owner);
  await request.delete(`${MOCKS}/webhooks/${bucket}`);
  context = await testContext(browser);
  page = await context.newPage();
  await useEnglish(page);
  const since = new Date(Date.now() - 1000);
  await page.goto("/login");
  await page.getByLabel("Email").fill(owner);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await page.goto(await magicLink(owner, since));
  await expect(page.getByRole("heading", { name: "Home" })).toBeVisible();
});

test.afterAll(async () => {
  await context.close();
});

test("an owner adds a webhook and sees the signing secret once", async () => {
  await openWebhooks();
  await expect(page.getByText("No webhooks yet")).toBeVisible();
  await expectAccessible(page, "webhooks empty");

  await page.getByRole("button", { name: "New webhook" }).first().click();
  const form = page.getByRole("dialog", { name: "New webhook" });
  await form.getByLabel("Address").fill(endpoint);
  await form.getByLabel("Description (optional)").fill("E2E receiver");
  // Click the label like a user; the visually hidden input sits under the control.
  await form.getByText("New product", { exact: true }).click();
  await expect(form.getByRole("checkbox", { name: "New product" })).toBeChecked();
  await expect(form).toContainText("product.created");
  await expectAccessible(page, "webhook form");
  await form.getByRole("button", { name: "Create" }).click();

  const dialog = page.getByRole("dialog", { name: "Copy the signing secret" });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByText("only time the secret is shown")).toBeVisible();
  await expect(dialog.getByText(/X-Signature: t=/)).toBeVisible();
  secret = await dialog.getByLabel("Signing secret").inputValue();
  expect(secret.length).toBeGreaterThan(20);
  await expectAccessible(page, "webhook secret");
  await dialog.getByRole("button", { name: "I have stored it" }).click();
  await expect(dialog).toBeHidden();

  const row = page.getByRole("row", { name: new RegExp(endpoint) });
  await expect(row).toContainText("New product");
  await expect(row).toContainText("Active");
  await expect(row).toContainText(`ends in ${secret.slice(-4)}`);
});

test("a product event is delivered with a valid signature and logged as succeeded", async ({
  request,
}) => {
  await configure(request, { secret, status: 200 });
  await createProduct(`Webhook E2E ${run} A`);
  await expect
    .poll(
      async () =>
        (await received(request)).filter(
          (d) => d.event === "product.created" && d.signature_valid === true,
        ).length,
      { timeout: 60_000, intervals: [1_000] },
    )
    .toBeGreaterThanOrEqual(1);

  await openWebhooks();
  await expectDelivery(/New product.*product\.created.*Succeeded.*200/);
  const row = page.getByRole("row", { name: /product\.created.*Succeeded/ }).first();
  await row.getByRole("button", { name: "New product", exact: true }).click();
  const payload = page.getByRole("dialog", { name: "Payload of “New product”" });
  await expect(payload).toContainText("product.created");
  await payload.getByRole("button", { name: "Close" }).first().click();
  await expectAccessible(page, "webhooks with deliveries");
});

test("a failing receiver shows a retrying delivery; a succeeded one can be redelivered", async ({
  request,
}) => {
  await configure(request, { status: 500 });
  const before = (await received(request)).length;
  await createProduct(`Webhook E2E ${run} B`);
  // The mock records the failed attempt too.
  await expect
    .poll(async () => (await received(request)).length, { timeout: 60_000, intervals: [1_000] })
    .toBeGreaterThan(before);

  await openWebhooks();
  await expectDelivery(/product\.created.*Retrying.*a problem on its side.*next try.*500/);
  const retrying = page.getByRole("row", { name: /Retrying/ }).first();
  await expect(retrying.getByRole("button", { name: /^Send again/ })).toHaveCount(0);

  await configure(request, { status: 200 });
  const first = (await received(request)).find(
    (d) => d.event === "product.created" && d.signature_valid === true,
  );
  expect(first?.webhook_id).toBeTruthy();
  const copies = async () =>
    (await received(request)).filter((d) => d.webhook_id === first?.webhook_id).length;
  expect(await copies()).toBe(1);

  const succeeded = page.getByRole("row", { name: /Succeeded/ }).last();
  await expect(succeeded.getByRole("button", { name: /^Send again/ })).toHaveCount(0);
  await succeeded.getByRole("button", { name: /^More actions: New product/ }).click();
  await page.getByRole("menuitem", { name: "Send again" }).click();
  const confirm = page.getByRole("dialog", { name: "Send “New product” again?" });
  await expect(confirm).toContainText("may process it twice");
  await confirm.getByRole("button", { name: "Send again" }).click();
  await expect(page.getByText("It will be sent again in a moment")).toBeVisible();
  await expect.poll(copies, { timeout: 60_000, intervals: [1_000] }).toBe(2);
});

test("a delivery that was given up is reachable from the top of the page", async () => {
  await openWebhooks();
  await expect(page.getByRole("table", { name: "Delivery log" })).toBeVisible();
  await expect(page.getByText("Deliveries that ran out of retries")).toHaveCount(0);
  sql(`UPDATE webhook_deliveries SET status = 'dead', last_error = 'HTTP 500', response_code = 500
    WHERE id = (SELECT d.id FROM webhook_deliveries d JOIN platform.tenants t ON t.id = d.tenant_id
                WHERE t.slug = 'wh-${run}' ORDER BY d.id LIMIT 1)`);
  await page.getByRole("button", { name: "Refresh" }).click();
  await page.getByRole("button", { name: "Show failed deliveries" }).click();
  await expect(page.getByRole("heading", { name: "Delivery log" })).toBeInViewport();
  await expect(page.getByLabel("Status")).toHaveValue("dead");
  const log = page.getByRole("table", { name: "Delivery log" });
  await expect(log.getByRole("row", { name: /Failed.*500/ })).toHaveCount(1);
  await expect(log.getByRole("row", { name: /Succeeded/ })).toHaveCount(0);
  await expect(page.getByText("Deliveries that ran out of retries")).toHaveCount(0);
  await expectAccessible(page, "failed webhook deliveries");

  const url = new URL(page.url());
  url.searchParams.set("subscription", "018f0000-0000-7000-8000-000000000000");
  await page.goto(url.href);
  await expect(page.getByText("No delivery matches the filters")).toBeVisible();
  await page.getByRole("button", { name: "Show failed deliveries" }).click();
  await expect(log.getByRole("row", { name: /Failed.*500/ })).toHaveCount(1);
});
