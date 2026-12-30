import {
  type APIRequestContext,
  type BrowserContext,
  expect,
  type Page,
  test,
} from "@playwright/test";
import { testContext } from "../rate-client";
import { createTenant, expectAccessible, magicLink, openPage, run, useEnglish } from "./support.ts";

test.describe.configure({ mode: "serial" });

const API = `http://api.localhost:${process.env.HTTP_PORT ?? "8080"}/admin/v1`;
const owner = `developers-${run}@example.test`;

let context: BrowserContext;
let page: Page;
let key = "";

async function openDevelopers() {
  await openPage(page, "Settings", "Integrations", "Developers");
  await expect(page.getByRole("heading", { name: "Developers", level: 1 })).toBeVisible();
}

async function ask(request: APIRequestContext, method: string, path: string, data?: object) {
  const answer = await request.fetch(`${API}${path}`, {
    method,
    data,
    headers: { authorization: `Bearer ${key}` },
  });
  return { status: answer.status(), body: await answer.json() };
}

test.beforeAll(async ({ browser }) => {
  createTenant(`dev-${run}`, `Developers ${run}`, owner);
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

test("an owner creates a key and sees it once", async () => {
  await openDevelopers();
  await expect(page.getByText("No keys yet")).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Address of the API" })).toHaveValue(API);
  await expect(page.getByRole("link", { name: "Developer documentation" })).toHaveAttribute(
    "href",
    `http://developers.localhost:${process.env.HTTP_PORT ?? "8080"}`,
  );
  await expectAccessible(page, "developers without keys");

  await page.getByRole("button", { name: "New key" }).click();
  const form = page.getByRole("dialog", { name: "New key" });
  const create = form.getByRole("button", { name: "Create the key" });
  await form.getByLabel("What is the key for?").fill("Warehouse");
  await expect(create).toBeDisabled();
  await form.getByLabel("Products").selectOption("Can read and change");
  await form.getByLabel("Stock").selectOption("Can read");
  await expectAccessible(page, "new API key");
  await create.click();

  const shown = page.getByRole("dialog", { name: "Copy the key" });
  key = await shown.getByLabel("API key").inputValue();
  expect(key).toMatch(/^ecp_[0-9a-f]{64}$/);
  await expectAccessible(page, "created API key");
  await shown.getByRole("button", { name: "I have stored it" }).click();

  const row = page.getByRole("listitem").filter({ hasText: "Warehouse" });
  await expect(row).toContainText("Products: can read and change");
  await expect(row).toContainText(`ecp_…${key.slice(-4)}`);
  await expect(row).toContainText("not used yet");
  await expect(page.getByText(key)).toHaveCount(0);
  await expectAccessible(page, "developers with a key");
});

test("the key does what it was allowed and nothing else, and the log names it", async ({
  request,
}) => {
  expect((await ask(request, "GET", "/products?limit=5")).status).toBe(200);
  const made = await ask(request, "POST", "/price-lists", {
    code: "wholesale",
    name: "Wholesale",
    currency: "CZK",
  });
  expect(made.status).toBe(201);

  const orders = await ask(request, "GET", "/orders");
  expect([orders.status, orders.body.code]).toEqual([403, "missing_scope"]);
  const staff = await ask(request, "GET", "/staff");
  expect([staff.status, staff.body.code]).toEqual([403, "not_for_apps"]);

  await page.goto("/audit-log");
  const change = page.getByRole("row").filter({ hasText: "Wholesale" });
  await expect(change).toContainText("Warehouse (API key)");
});

test("a revoked key stops at once", async ({ request }) => {
  await openDevelopers();
  await expect(page.getByRole("listitem").filter({ hasText: "Warehouse" })).toContainText(
    "last used",
  );
  await page.getByRole("button", { name: "Revoke: Warehouse" }).click();
  const confirm = page.getByRole("dialog", { name: "Revoke the key “Warehouse”?" });
  await confirm.getByRole("button", { name: "Revoke" }).click();
  await expect(page.getByText("No keys yet")).toBeVisible();
  const refused = await ask(request, "GET", "/products");
  expect([refused.status, refused.body.code]).toEqual([401, "invalid_api_key"]);
});
