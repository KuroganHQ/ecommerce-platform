import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  createTenant,
  env,
  expectAccessible,
  magicLink,
  openPage,
  run,
  sql,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });
const owner = `shopify-owner-${run}@example.test`;
const slug = `shopify-${run}`;
const old = `juniper-${run}`;
const stand = `http://mocks.localhost:${env("HTTP_PORT", "8080")}/shopify/test/${old}`;
let tenant: string;
let context: BrowserContext;
let page: Page;

const card = (name: string) => page.getByRole("region", { name, exact: true });
const become = async (state: object) => {
  const res = await fetch(stand, { method: "PUT", body: JSON.stringify(state) });
  expect(res.status).toBe(204);
};
const check = () => page.getByRole("button", { name: "Check what will be moved" });
const giveKey = async (secret: string, address = `https://${old}.myshopify.com/admin`) => {
  const keys = card("Give us a key that can only read");
  await keys.getByLabel("Shopify address of your shop").fill(address);
  await keys.getByLabel("Client ID").fill("local-shopify-client");
  await keys.getByLabel("Client secret or access token").fill(secret);
  await keys.getByRole("button", { name: "Save the key" }).click();
};
const finish = async () => {
  await page.getByRole("button", { name: "Move it into my shop" }).first().click();
  await expect(page.getByRole("heading", { name: "Your shop is here" })).toBeVisible({
    timeout: 90_000,
  });
};
const read = async () => {
  await check().click();
  await expect(page.getByRole("heading", { name: "We have read your old shop" })).toBeVisible({
    timeout: 90_000,
  });
};

test.beforeAll(async ({ browser }) => {
  tenant = createTenant(slug, `Shopify ${run}`, owner).tenant_id;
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
  await fetch(stand, { method: "DELETE" });
  await context?.close();
});

test("shows how to make the key and asks for the right address", async () => {
  await openPage(page, "Settings", "Import", "Move a whole shop");
  await page.getByRole("radio", { name: "Shopify" }).check();
  await expect(page.getByRole("radio", { name: /^Connect it with a key/ })).toBeChecked();
  await page.getByRole("textbox", { name: "Address of your shop" }).fill("juniper.example");
  const list = "**/admin/v1/moves";
  await page.route(list, async (route) => {
    if (route.request().method() === "GET") await new Promise((r) => setTimeout(r, 1000));
    await route.fallback();
  });
  const listed = page.waitForResponse((r) => r.url().endsWith("/moves") && r.status() === 200);
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  const typed = card("Give us a key that can only read").getByLabel("Client ID");
  await typed.fill("typed before the page heard back");
  await listed;
  await page.waitForTimeout(300);
  await expect(typed).toHaveValue("typed before the page heard back");
  await page.unroute(list);

  const keys = card("Give us a key that can only read");
  await expect(keys.getByLabel("Rights for Scopes", { exact: true })).toHaveValue(
    /read_all_orders,.*read_translations/,
  );
  await expect(check()).toBeDisabled();
  await expectAccessible(page, "move-shopify-key");
  await giveKey("wrong", "www.juniper.example");
  await expect(keys.getByRole("alert")).toContainText("ends with .myshopify.com");
});

test("says what a wrong secret, a missing right and held back people mean", async () => {
  await become({ customerData: "refused", scopes: ["read_products", "read_orders"] });
  await giveKey("wrong");
  await expect(card("Your old shop").getByRole("alert")).toContainText("refused the key");

  await page.getByRole("button", { name: "Give another key" }).click();
  await giveKey("local-shopify-secret");
  const shop = card("Your old shop");
  await expect(shop).toContainText("We reached Juniper Kiln (juniper.example).");
  await expect(shop).toContainText("only the orders of the last 60 days");
  await expect(shop).toContainText("The key is missing some rights");

  const scopes = await shop.getByLabel("Rights for Scopes", { exact: true }).inputValue();
  await become({ scopes: scopes.split(",") });
  await shop.getByRole("button", { name: "Ask again" }).click();
  await expect(shop).toContainText("Shopify holds back your customers' names");
  await expect(shop).toContainText("give us Customers and Orders");
  await expectAccessible(page, "move-shopify-rights");
  await read();
  await expect(card("What you will have")).toContainText("Shopify holds back your customers'");
  await expect(card("What needs your hand")).toContainText("Some parts could not be read.");
  await become({ customerData: "granted" });
  await page.getByRole("button", { name: "Change the key" }).click();
  await expect(shop).toContainText("The key can read everything we need.");
});

test("counts the stock of the places the merchant sells from", async () => {
  const shop = card("Your old shop");
  await expect(shop.getByRole("checkbox", { name: "Sklad" })).toBeChecked();
  await shop.getByText("Prodejna", { exact: true }).click();
  await expect(shop.getByRole("checkbox", { name: "Prodejna" })).not.toBeChecked();
  await expect(shop.getByRole("checkbox", { name: "Sklad" })).toBeDisabled();
});

test("reports what comes, what stays and what needs a hand", async () => {
  test.setTimeout(240_000);
  await read();
  const have = card("What you will have").getByRole("listitem");
  await expect(have.filter({ has: page.getByText("Products", { exact: true }) })).toContainText(
    "6",
  );
  await expect(
    have.filter({ has: page.getByText("Pages and posts", { exact: true }) }),
  ).toContainText("4");
  await expect(card("What needs your hand")).toContainText("condition we cannot copy exactly");
  await expect(card("What stays behind")).toContainText("Gift cards on sale");
  await expect(card("Good to know")).toContainText("Collections that Shopify fills by rules");
  await expectAccessible(page, "move-shopify-report");
  expect(sql(`SELECT count(*) FROM products WHERE tenant_id = '${tenant}'`)).toBe("0");
});

test("moves the shop, leads old addresses here and forgets the key", async () => {
  test.setTimeout(240_000);
  await finish();
  const one = (query: string) => sql(`${query} AND tenant_id = '${tenant}'`);
  const leads = (from: string) => one(`SELECT to_path FROM redirects WHERE from_path = '${from}'`);
  expect(leads("/products/tricko-basic")).toBe("/p/tricko-basic");
  expect(leads("/collections/obleceni")).toBe("/c/obleceni");
  expect(leads("/denik")).toBe("/blog");
  expect(
    sql(
      `SELECT l.on_hand FROM inventory_levels l JOIN variants v ON v.id = l.variant_id
       WHERE v.sku = '0006-B' AND v.tenant_id = '${tenant}'`,
    ),
  ).toBe("6");
  expect(one("SELECT count(*) FROM shop_moves WHERE access IS NOT NULL")).toBe("0");
  expect(one("SELECT count(*) FROM email_messages WHERE true")).toBe("0");
});

test("brings what is new a week later and keeps the work done here", async () => {
  test.setTimeout(240_000);
  const name = `UPDATE product_translations SET name = 'Our own name' WHERE slug = 'tricko-basic'`;
  sql(`${name} AND tenant_id = '${tenant}'`);
  await become({ later: true });
  await page.goto("/move");
  await expect(card("Before you switch over")).toContainText("give us the key once more");
  await page.getByRole("button", { name: "Bring what is new", exact: true }).click();
  await giveKey("local-shopify-secret", "other.myshopify.com");
  await expect(card("Give us a key that can only read").getByRole("alert")).toContainText(
    "You moved another shop from this address before",
  );
  await giveKey("local-shopify-secret");
  const again = card("Your old shop");
  await become({ closed: ["gid://shopify/Location/401"] });
  await page.reload();
  await expect(again).toContainText("Choose again where you sell from.");
  await expect(again.getByRole("checkbox", { name: "Prodejna" })).not.toBeChecked();
  await check().click();
  await expect(page.getByRole("alert").filter({ hasText: "The move stopped" })).toContainText(
    "no longer in the old shop",
    { timeout: 60_000 },
  );
  await become({ closed: [] });
  await page.reload();
  await expect(again).toContainText("The key can read everything we need.");
  await expect(again.getByRole("checkbox", { name: "Sklad" })).toBeChecked();
  await expect(again.getByRole("checkbox", { name: "Prodejna" })).not.toBeChecked();
  await read();
  await finish();
  const names = `SELECT string_agg(name, ',' ORDER BY name) FROM product_translations
    WHERE slug IN ('tricko-basic', 'ponozky') AND locale = 'cs' AND tenant_id = '${tenant}'`;
  expect(sql(names)).toBe("Our own name,Ponožky");
  expect(
    sql(
      `SELECT l.on_hand FROM inventory_levels l JOIN variants v ON v.id = l.variant_id
       WHERE v.sku = '0006-B' AND v.tenant_id = '${tenant}'`,
    ),
  ).toBe("6");
  const jana = `SELECT status FROM subscribers WHERE email = 'jana@example.com'`;
  expect(sql(`${jana} AND tenant_id = '${tenant}'`)).toBe("unsubscribed");
});

test("a key typed for one old shop never lands in the move of another", async () => {
  await page.goto("/move");
  await page.getByRole("button", { name: "Move another shop" }).click();
  let answer = () => {};
  const answered = new Promise<void>((done) => {
    answer = done;
  });
  await page.route("**/admin/v1/moves", async (route) => {
    if (route.request().method() === "GET") await answered;
    await route.fallback();
  });
  const start = async (tab: Page, address: string) => {
    await tab.getByRole("radio", { name: "Shopify" }).check();
    await tab.getByRole("textbox", { name: "Address of your shop" }).fill(address);
    await tab.getByRole("button", { name: "Continue", exact: true }).click();
    await expect(tab.getByText(`Moving from ${address}`, { exact: true })).toBeVisible();
  };
  await start(page, "first.example");
  const secret = page.getByLabel("Client secret or access token");
  await secret.fill("the key of the first shop");

  const other = await context.newPage();
  await useEnglish(other);
  await other.goto("/move");
  await other.getByRole("button", { name: "End the move" }).click();
  await other.getByRole("dialog").getByRole("button", { name: "End the move" }).click();
  await other.getByRole("button", { name: "Move another shop" }).click();
  await start(other, "second.example");

  answer();
  await expect(page.getByText("Moving from second.example", { exact: true })).toBeVisible();
  await expect(secret).toHaveValue("");
  await other.close();
});
