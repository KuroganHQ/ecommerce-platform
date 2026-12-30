import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import {
  acceptAndPlace,
  CZ,
  fillContactAndAddress,
  newPage,
  toCheckout,
} from "../checkout/support";
import { testContext } from "../rate-client";
import {
  adminApi,
  createTenant,
  dockerLogs,
  expectAccessible,
  magicLink,
  openPage,
  run,
  signInOwner,
  sql,
  tooWide,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const port = process.env.HTTP_PORT ?? "8080";
const API = `http://api.localhost:${port}`;
const developer = `app-developer-${run}@example.test`;
const name = `Stock robot ${run}`;
const slug = `stock-robot-${run}`;
const address = `http://robot-${run}.example.test`;

let context: BrowserContext;
let page: Page;
let clientId = "";
let clientSecret = "";

async function installCode(at: Page, start: () => Promise<void>): Promise<string> {
  const arrived = at.waitForURL(`${address}/install?code=*`);
  await start();
  await arrived;
  return new URL(at.url()).searchParams.get("code") ?? "";
}

const exchange = (code: string, secret = clientSecret) =>
  page.request.post(`${API}/oauth/token`, {
    form: {
      grant_type: "authorization_code",
      client_id: clientId,
      client_secret: secret,
      code,
    },
  });

const get = (key: string, path: string) =>
  page.request.get(`${API}/admin/v1${path}`, { headers: { authorization: `Bearer ${key}` } });

test.beforeAll(async ({ browser }) => {
  createTenant(`apps-${run}`, `Robot makers ${run}`, developer);
  context = await testContext(browser);
  page = await context.newPage();
  await context.route(`${address}/**`, (route) =>
    route.fulfill({ contentType: "text/html", body: "<h1>Robot is connected</h1>" }),
  );
  await useEnglish(page);
  const since = new Date(Date.now() - 1000);
  await page.goto("/login");
  await page.getByLabel("Email").fill(developer);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await page.goto(await magicLink(developer, since));
  await expect(page.getByRole("heading", { name: "Home" })).toBeVisible();
});

test.afterAll(async () => {
  await context.close();
});

test("a developer registers an app and sees its secrets once", async () => {
  await openPage(page, "Settings", "Integrations", "Developers");
  await expect(page.getByText("No apps yet")).toBeVisible();
  await page.getByRole("link", { name: "Register an app" }).click();
  const register = page.getByRole("button", { name: "Register an app" });
  await expect(register).toBeDisabled();
  await page.getByLabel("Name *", { exact: true }).fill(name);
  await page.getByLabel("One sentence about it").fill("Orders goods before you run out of them");
  await page.getByLabel("Description *", { exact: true }).fill("Watches your stock every hour.");
  await page.getByLabel("Category").selectOption("Products");
  await page.getByLabel("Website").fill(address);
  await page.getByLabel("Email for help").fill("help@example.test");
  await page.getByLabel("Privacy policy").fill(`${address}/privacy`);
  await page.getByLabel("Install address").fill("http://10.0.0.1/install");
  await page.getByLabel("Webhook address").fill(`${address}/webhooks`);
  await page.getByLabel("Stock", { exact: true }).selectOption("Can read");
  await page.getByText("Order shipped", { exact: true }).click();
  await expect(page.getByRole("checkbox", { name: "Order shipped" })).toBeChecked();
  await expectAccessible(page, "register an app");
  await register.click();
  await expect(page.getByLabel("Install address")).toBeFocused();
  await expect(page.getByText("Enter a valid public URL")).toBeVisible();
  await page.getByLabel("Install address").fill(`${address}/install`);
  await register.click();

  const shown = page.getByRole("dialog", { name: "The app is registered" });
  clientId = await shown.getByRole("textbox", { name: "Client ID" }).inputValue();
  clientSecret = await shown.getByRole("textbox", { name: "Client secret" }).inputValue();
  expect(clientSecret).toMatch(/^ecs_[0-9a-f]{64}$/);
  await expect(shown.getByRole("textbox", { name: "Signing secret" })).toHaveValue(
    /^whsec_[0-9a-f]{64}$/,
  );
  await expectAccessible(page, "secrets of a new app");
  await shown.getByRole("button", { name: "I have stored it" }).click();
  await expect(page.getByRole("heading", { name, level: 1 })).toBeVisible();
  await expect(page.getByText(clientSecret)).toHaveCount(0);
});

test("the app works in its own shop at once, with a code that works once", async () => {
  await page.getByRole("link", { name: "See the app as a shop sees it" }).click();
  await expect(page.getByText("nobody from the platform has checked it").first()).toBeVisible();
  await page.getByRole("button", { name: "Install", exact: true }).click();
  const consent = page.getByRole("dialog", { name: `Install “${name}”?` });
  await expect(consent).toContainText("How many pieces you have in stock");
  await expect(consent).not.toContainText("The app can change");
  const shipped = consent.getByRole("listitem").filter({ hasText: "Order shipped" });
  await expect(shipped).toContainText("Personal data");
  await expect(shipped).toContainText("the tracking number of the parcel");
  await expectAccessible(page, "consent");
  const code = await installCode(page, () =>
    consent.getByRole("button", { name: "Allow and install" }).click(),
  );

  expect((await exchange(code, "ecs_guess")).status()).toBe(401);
  const answer = await exchange(code);
  expect(answer.status()).toBe(200);
  const token = (await answer.json()) as { access_token: string; scope: string };
  expect(token.scope).toBe("inventory:read");
  expect((await exchange(code)).status()).toBe(400);
  expect((await get(token.access_token, "/inventory")).status()).toBe(200);
  expect((await get(token.access_token, "/orders")).status()).toBe(403);

  await page.goto(`/apps/${slug}`);
  await expect(page.getByText("Last time it worked with the shop")).toBeVisible();
  await expect(page.getByText("The app is not connected yet")).toHaveCount(0);
  await expectAccessible(page, "installed app");
  await page.getByRole("button", { name: "Uninstall" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Uninstall" }).click();
  await expect(page.getByRole("button", { name: "Install", exact: true })).toBeVisible();
  expect((await get(token.access_token, "/inventory")).status()).toBe(401);
});

test("the operator sends the app back, then lists it, and can stop it", async ({ browser }) => {
  const editor = `/settings/developers/apps/${clientId}`;
  await page.goto(editor);
  await page.getByRole("button", { name: "Send for approval" }).click();
  await expect(page.getByText("The platform is looking at the app")).toBeVisible();

  await page.goto("/platform/apps");
  await expect(page.getByText("Only platform superadmins")).toBeVisible();
  sql(
    `INSERT INTO platform.platform_admins (user_id) SELECT user_id FROM staff_members WHERE email = '${developer}'`,
  );
  await page.reload();
  const card = page.getByRole("region", { name });
  await expect(card).toContainText(`From the shop Robot makers ${run}`);
  await expectAccessible(page, "apps to approve");
  await card.getByRole("button", { name: "Send back" }).click();
  const back = page.getByRole("dialog", { name: `Send “${name}” back?` });
  await back.getByLabel("Reason").fill("Say what you order and from whom.");
  await back.getByRole("button", { name: "Send back" }).click();
  await expect(card).toHaveCount(0);

  await page.goto(editor);
  await expect(page.getByText("Say what you order and from whom.")).toBeVisible();
  await page.getByLabel("Description *", { exact: true }).fill("Orders goods from your suppliers.");
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("App saved")).toBeVisible();
  await page.getByRole("button", { name: "Send for approval" }).click();
  await expect(page.getByText("The platform is looking at the app")).toBeVisible();

  await page.goto("/platform/apps");
  await card.getByRole("button", { name: "Put into the catalog" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Put into the catalog" }).click();
  await expect(card).toHaveCount(0);

  const merchant = await signInOwner(browser);
  await openPage(merchant, "Apps");
  const more = merchant.getByRole("region", { name: "You can add" });
  await expect(more.getByRole("link", { name })).toBeVisible();

  await page.getByText(/^In the catalog \(/).click();
  await card.getByRole("button", { name: "Suspend" }).click();
  const stop = page.getByRole("dialog", { name: `Suspend “${name}”?` });
  await stop.getByLabel("Reason").fill("The company no longer exists.");
  await stop.getByRole("button", { name: "Suspend" }).click();
  await expect(card).toHaveCount(0);
  await merchant.reload();
  await expect(merchant.getByRole("heading", { name: "Apps", level: 1 })).toBeVisible();
  await expect(merchant.getByRole("link", { name: "Order notes" })).toBeVisible();
  await expect(merchant.getByRole("link", { name })).toHaveCount(0);
  await merchant.context().close();
});

test("an app stopped during its review can always be allowed again", async () => {
  const again = `Second robot ${run}`;
  const listed = await adminApi<{ items: { id: string; latest: Record<string, unknown> }[] }>(
    page,
    "GET",
    "/my-apps",
  );
  const { id: _, state, reason, created_at, icon_key, ...draft } = listed.items[0]?.latest ?? {};
  expect([state, reason, created_at, icon_key]).toHaveLength(4);
  const { app } = await adminApi<{ app: { id: string; slug: string; latest: { id: string } } }>(
    page,
    "POST",
    "/my-apps",
    { ...draft, name: again },
  );
  await adminApi(page, "POST", `/my-apps/${app.id}/submit`);
  await page.goto("/platform/apps");
  const card = page.getByRole("region", { name: again });
  await card.getByRole("button", { name: "Suspend" }).click();
  const stop = page.getByRole("dialog", { name: `Suspend “${again}”?` });
  await stop.getByLabel("Reason").fill("Looks like spam.");
  await stop.getByRole("button", { name: "Suspend" }).click();
  await card.getByRole("button", { name: "Send back" }).click();
  const back = page.getByRole("dialog", { name: `Send “${again}” back?` });
  await back.getByLabel("Reason").fill("Looks like spam.");
  await back.getByRole("button", { name: "Send back" }).click();
  await expect(card).toHaveCount(0);
  await page.getByText(/^Suspended \(/).click();
  await card.getByRole("button", { name: "Allow again" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Allow again" }).click();
  await expect(card).toHaveCount(0);
});

test("a new address on the same server is said in words", async () => {
  await page.goto(`/apps/second-robot-${run}`);
  await page.getByRole("button", { name: "Install", exact: true }).click();
  const consent = page.getByRole("dialog", { name: `Install “Second robot ${run}”?` });
  await installCode(page, () => consent.getByRole("button", { name: "Allow and install" }).click());
  await page.goto("/settings/developers");
  await page.getByRole("link", { name: `Second robot ${run}` }).click();
  await page.getByLabel("Webhook address").fill(`${address}/webhooks/v2`);
  await page.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("App saved")).toBeVisible();
  await page.getByRole("link", { name: "See the app as a shop sees it" }).click();
  await page.getByRole("button", { name: "See what is new" }).click();
  const changed = page.getByRole("dialog", { name: `Allow this to “Second robot ${run}”?` });
  await expect(changed).toContainText("The app has a new address on the same server");
  await expect(changed).toContainText("What it sees and may change stays the same.");
  await expect(changed.getByText("New", { exact: true })).toHaveCount(0);
  await expectAccessible(page, "consent to a new address");
});

test("a shop installs the sample app, which writes down an order until it is uninstalled", async ({
  browser,
}) => {
  const shop = await signInOwner(browser);
  const logged = () => dockerLogs("app-order-notes");
  await openPage(shop, "Apps");
  await expectAccessible(shop, "apps");
  await shop.setViewportSize({ width: 390, height: 844 });
  expect(await tooWide(shop)).toEqual([]);
  await shop.getByRole("link", { name: "Order notes" }).click();
  await shop.getByRole("button", { name: "Install", exact: true }).click();
  const consent = shop.getByRole("dialog", { name: "Install “Order notes”?" });
  await expect(consent).toContainText("names, addresses, phones and emails of customers");
  await expect(consent.getByText("Personal data", { exact: true })).toBeVisible();
  await expect(consent).toContainText("New order");
  await consent.getByRole("button", { name: "Allow and install" }).click();
  await expect(shop.getByRole("heading", { name: "Order notes is connected" })).toBeVisible();
  await expect(shop.getByText("every new order of Lnen & Co.")).toBeVisible();

  await shop.setViewportSize({ width: 1280, height: 720 });
  await shop.goto("/settings/webhooks");
  await expect(shop.getByText("Belongs to the app Order notes")).toBeVisible();

  const buyer = await newPage(browser);
  const email = `apps-${run}@example.test`;
  await toCheckout(buyer, CZ, "tricko-henley");
  await fillContactAndAddress(buyer, email);
  await buyer.getByRole("radio", { name: /na adresu/ }).check();
  await buyer.getByRole("radio", { name: /Bankovní převod/ }).check();
  await acceptAndPlace(buyer);
  await buyer.waitForURL(/\/o\/[0-9a-f]{64}$/);
  await buyer.context().close();
  const number = sql(`SELECT number FROM orders WHERE email = '${email}'`);
  await expect.poll(logged, { timeout: 30_000 }).toContain(`Lnen & Co.: order ${number} for `);

  await shop.goto("/apps/order-notes");
  await shop.getByRole("button", { name: "Uninstall" }).click();
  await shop.getByRole("dialog").getByRole("button", { name: "Uninstall" }).click();
  await expect(shop.getByRole("button", { name: "Install", exact: true })).toBeVisible();
  await expect.poll(logged, { timeout: 30_000 }).toContain("uninstalled from Lnen & Co.");
  await shop.context().close();
});
