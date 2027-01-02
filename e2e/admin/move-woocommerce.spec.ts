import { readFileSync } from "node:fs";
import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import { createTenant, expectAccessible, magicLink, run, sql, useEnglish } from "./support.ts";

test.describe.configure({ mode: "serial" });
const owner = `woo-owner-${run}@example.test`;
const old = `mocks:4010/woo/shop-${run}`;
const fixture = (name: string) => new URL(`../../fixtures/woocommerce/${name}`, import.meta.url);
let tenant: string;
let context: BrowserContext;
let page: Page;

const card = (name: string) => page.getByRole("region", { name, exact: true });
const part = (name: string) =>
  card("What you will have").getByRole("listitem").filter({ hasText: name });
const count = (table: string) => sql(`SELECT count(*) FROM ${table} WHERE tenant_id = '${tenant}'`);

async function start(way: string, address: string) {
  await page.goto("/move?from=woocommerce");
  await expect(page.getByRole("radio", { name: "WooCommerce" })).toBeChecked();
  await page.getByRole("radio", { name: way }).check();
  await page.getByRole("textbox", { name: "Address of your shop" }).fill(address);
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await expect(page.getByText(`Moving from ${address}`, { exact: true })).toBeVisible();
}

async function giveKey(key: string, secret: string) {
  await page.getByLabel("Consumer key").fill(key);
  await page.getByLabel("Consumer secret").fill(secret);
  await page.getByRole("button", { name: "Save the key" }).click();
  await expect(page.getByText("We have the key")).toBeVisible();
}

const check = () => page.getByRole("button", { name: "Check what will be moved" }).click();
const isRead = () =>
  expect(page.getByRole("heading", { name: "We have read your old shop" })).toBeVisible({
    timeout: 90_000,
  });

async function endMove() {
  await page.getByRole("button", { name: "End the move" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "End the move" }).click();
}

test.beforeAll(async ({ browser }) => {
  tenant = createTenant(`woo-${run}`, `Woo ${run}`, owner).tenant_id;
  context = await testContext(browser);
  page = await context.newPage();
  await useEnglish(page);
  await page.goto("/login");
  const since = new Date(Date.now() - 1000);
  await page.getByLabel("Email").fill(owner);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await page.goto(await magicLink(owner, since));
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
});
test.afterAll(async () => {
  await context?.close();
});

test("keeps a key that is typed while the page looks for news", async () => {
  let release = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.goto("/move?from=woocommerce");
  await page.getByRole("textbox", { name: "Address of your shop" }).fill(old);
  await page.route("**/admin/v1/moves", async (route) => {
    if (route.request().method() === "GET") await held;
    await route.continue();
  });
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await page.getByLabel("Consumer key").fill("ck_read");
  const news = page.waitForResponse((r) => r.url().endsWith("/admin/v1/moves"));
  release();
  await news;
  await expect(page.getByLabel("Consumer key")).toHaveValue("ck_read");
  await page.waitForTimeout(500);
  await expect(page.getByLabel("Consumer key")).toHaveValue("ck_read");
  await page.unroute("**/admin/v1/moves");
  await endMove();
});

test("says what is wrong with the key and goes on with a right one", async () => {
  test.setTimeout(180_000);
  await start("Connect it with a key", old);
  await expect(card("Give us a key that can only read")).toContainText("REST API");
  await expect(page.getByRole("button", { name: "Check what will be moved" })).toBeDisabled();
  await expectAccessible(page, "woo-key");
  await giveKey("ck_read", "cs_mistyped");
  await check();
  await expect(page.getByRole("alert")).toContainText("The old shop refused the key.", {
    timeout: 60_000,
  });
  await giveKey("ck_read", "cs_read");
  await check();
  await isRead();
});

test("counts everything the key opens", async () => {
  await expect(part("Categories")).toContainText("3");
  await expect(part("Products")).toContainText("11");
  await expect(part("Products")).toContainText("4 left out");
  await expect(part("Customers")).toContainText("2");
  await expect(part("Past orders")).toContainText("714");
  await expect(part("Pages and posts")).toContainText("3");
  await expect(card("What needs your hand")).toContainText("1050");
  await expectAccessible(page, "woo-report");
  expect(await page.content()).not.toContain("cs_read");
});

test("moves the shop, keeps its links and forgets the key", async () => {
  test.setTimeout(240_000);
  await page.getByRole("button", { name: "Move it into my shop" }).first().click();
  await expect(page.getByRole("heading", { name: "Your shop is here" })).toBeVisible({
    timeout: 120_000,
  });
  await expect(page.getByText(/All \d+ pictures are here\./)).toBeVisible({ timeout: 120_000 });
  expect(count("products")).toBe("11");
  expect(count("archived_orders")).toBe("2");
  expect(count("email_messages")).toBe("0");
  const path = `/woo/shop-${run}/obchod/obleceni/tricka-mikiny/tricko-basic`;
  expect(
    sql(`SELECT to_path FROM redirects WHERE tenant_id = '${tenant}' AND from_path = '${path}'`),
  ).toBe("/p/tricko-basic");
  expect(
    sql(
      `SELECT bool_and(access IS NULL AND access_names = '{}') FROM shop_moves WHERE tenant_id = '${tenant}'`,
    ),
  ).toBe("t");
});

test("another shop comes by files and is asked about VAT", async () => {
  test.setTimeout(180_000);
  await page.getByRole("button", { name: "Move another shop" }).click();
  await page.getByRole("radio", { name: "WooCommerce" }).check();
  await page.getByRole("radio", { name: "Upload files" }).check();
  await page.getByRole("textbox", { name: "Address of your shop" }).fill("obchod.example");
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  const withoutVat = page.getByRole("checkbox", { name: "The prices in the file are without VAT" });
  await page.getByText("The prices in the file are without VAT").click();
  await expect(withoutVat).toBeChecked();
  const upload = (name: string, file: string, as: string, mimeType: string) =>
    card(name)
      .getByLabel(/^Upload the file/)
      .setInputFiles({ name: as, mimeType, buffer: readFileSync(fixture(file)) });
  await upload("Products", "products.csv", "products.csv", "text/csv");
  await expect(card("Products").getByText("We understand this file")).toBeVisible();
  await upload("Pages, posts and the menu", "content.wxr.xml", "wordpress.xml", "text/xml");
  await expect(
    card("Pages, posts and the menu").getByText("We understand this file"),
  ).toBeVisible();
  await expectAccessible(page, "woo-files");
  const button = page.getByRole("button", { name: "Check what will be moved" });
  let answered = () => {};
  const held = new Promise<void>((resolve) => {
    answered = resolve;
  });
  await page.route("**/access", async (route) => {
    await held;
    await route.continue();
  });
  await page.getByText("The prices in the file are without VAT").click();
  await expect(button).toBeDisabled();
  answered();
  await expect(button).toBeEnabled();
  await page.unroute("**/access");
  await page.getByText("The prices in the file are without VAT").click();
  await expect(withoutVat).toBeChecked();
  await check();
  await isRead();
  await expect(part("Products")).toContainText("7all new");
  await expect(card("What needs your hand")).toContainText(
    "whose code another product already has",
  );
  await expect(card("Good to know")).toContainText("Prices were without VAT.");
  await endMove();
});
