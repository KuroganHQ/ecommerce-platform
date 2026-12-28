import {
  type APIRequestContext,
  type Browser,
  type BrowserContext,
  expect,
  type Page,
  test,
} from "@playwright/test";
import { checkoutOf, submitStart } from "../checkout/support";
import { tabTo } from "../keyboard";
import { rateHeaders, testContext } from "../rate-client";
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

const READY = env("SAME_ORIGIN_CHECKOUT_READY", "0") === "1";
const slug = `co-${run}`;
const owner = `co-owner-${run}@example.test`;
const origin = `https://${slug}.localhost`;
const ATTESTATION =
  "I know the full history of this exact web address. It never served a website outside this platform, under me or an earlier owner.";
const RESTART =
  "Everyone who is just finishing an order has to start the checkout again, on all addresses of the shop. Links to orders in emails keep working.";
const ROLLBACK = `First make sure checkout.${slug}.localhost works: without its DNS record and certificate, customers of ${slug}.localhost cannot finish an order.`;
const SHOP = `${slug}.localhost`;
const SEPARATE = `Customers finish their order at:checkout.${SHOP}`;
const HERE = `Customers finish their order at:${SHOP}`;

let browser: Browser;
let context: BrowserContext;
let page: Page;
let shop: string;
let variant: string;

const row = () =>
  page
    .getByRole("main")
    .getByRole("listitem")
    .filter({ has: page.getByRole("heading", { name: SHOP, exact: true }) });
const fact = (name: string) => row().locator("dt", { hasText: name }).locator("+ dd");
const details = () => row().getByText("Show technical details");
const dialog = () => page.getByRole("dialog");

async function adminApi(request: APIRequestContext) {
  const token: string = await page.evaluate(async () => {
    const res = await fetch("/api/auth/token", { credentials: "same-origin" });
    return ((await res.json()) as { token: string }).token;
  });
  const tenant = await page.evaluate(() => localStorage.getItem("admin.tenant") ?? "");
  const base = `http://api.localhost:${new URL(page.url()).port}/admin/v1`;
  const headers = { authorization: `Bearer ${token}`, "x-tenant-id": tenant };
  return {
    get: (path: string) => request.get(`${base}${path}`, { headers }),
    post: (path: string, data: unknown) => request.post(`${base}${path}`, { headers, data }),
    put: (path: string, data: unknown) => request.put(`${base}${path}`, { headers, data }),
  };
}

async function sellable(request: APIRequestContext): Promise<string> {
  const api = await adminApi(request);
  const markets = (await (await api.get("/markets")).json()) as {
    items: { id: string; code: string }[];
  };
  const cz = markets.items.find((m) => m.code === "cz")?.id ?? "";
  const tax = await api.put("/tax-profile", {
    establishment_country: "CZ",
    vat_payer: true,
    vat_id: "CZ12345678",
    sk_ic_dph: null,
    distance_sales_mode: "destination",
  });
  expect(tax.status()).toBe(200);
  const list = await api.post("/price-lists", {
    code: "czk",
    name: "CZK",
    currency: "CZK",
    market_ids: [cz],
  });
  expect(list.status()).toBe(201);
  const listId = ((await list.json()) as { id: string }).id;
  const product = await api.post("/products", {
    status: "active",
    translations: [{ locale: "cs", name: "Tričko", slug: `tricko-${run}` }],
    variants: [{ sku: `CO-${run}` }],
  });
  expect(product.status()).toBe(201);
  const id = ((await product.json()) as { variants: { id: string }[] }).variants[0]?.id ?? "";
  const price = await api.put(`/price-lists/${listId}/prices`, {
    items: [{ variant_id: id, amount_minor: 19900 }],
  });
  expect(price.status()).toBe(200);
  const stock = await api.post(`/inventory/${id}/adjustments`, { on_hand: 10 });
  expect(stock.status()).toBe(201);
  return id;
}

async function openCheckout(): Promise<{ status: () => Promise<number> }> {
  const shopper = await (await testContext(browser)).newPage();
  await shopper.goto(`${shop}/`);
  const added = await shopper.request.post(`${shop}/_p/cart/lines`, {
    headers: { origin: shop, ...rateHeaders(shopper) },
    data: { variant_id: variant, quantity: 1 },
  });
  expect(added.status()).toBe(200);
  await Promise.all([shopper.waitForURL(`${checkoutOf(shop)}/`), submitStart(shopper)]);
  const status = async () =>
    (
      await shopper.request.get(`${checkoutOf(shop)}/_p/checkout`, {
        headers: rateHeaders(shopper),
      })
    ).status();
  expect(await status(), "the checkout is open").toBe(200);
  return { status };
}

const move = () => row().getByRole("button", { name: /^Move the checkout/ });

async function switchMode(to: string) {
  const generation = fact("Number of the setting");
  const before = Number(await generation.textContent());
  await move().click();
  await expect(page.getByRole("dialog", { name: `Move the checkout to ${to}?` })).toBeVisible();
  await expect(dialog()).toContainText(RESTART);
  if (to !== SHOP) await expect(dialog()).toContainText(ROLLBACK);
  else await expect(dialog()).not.toContainText(ROLLBACK);
  const [res] = await Promise.all([
    page.waitForResponse((r) => r.url().endsWith("/admin/v1/checkout-origins/mode")),
    dialog().getByRole("button", { name: "Move the checkout" }).click(),
  ]);
  expect(res.status()).toBe(200);
  await expect(dialog()).toBeHidden();
  await expect(generation).toHaveText(String(before + 1));
}

test.beforeAll(async ({ browser: b }) => {
  browser = b;
  createTenant(slug, `Checkout origins ${run}`, owner);
  context = await testContext(b);
  page = await context.newPage();
  await useEnglish(page);
  await page.goto("/login");
  const since = new Date(Date.now() - 1000);
  await page.getByLabel("Email").fill(owner);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await page.goto(await magicLink(owner, since));
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
  shop = `http://${slug}.localhost:${new URL(page.url()).port}`;
});
test.afterAll(async () => {
  await context?.close();
});

test("owner confirms a platform address; a statement about it is refused", async ({ request }) => {
  await openPage(page, "Settings", "Shop", "Checkout domains");
  await expect(page.getByRole("heading", { name: "Checkout domains", level: 1 })).toBeVisible();
  await expect(row()).toContainText(SEPARATE);
  await expect(row()).toContainText(READY ? "It can move to:" : "Later it can move to:");
  await expect(row(), "listed as missing, whatever else is not ready").toContainText(
    `confirm that ${SHOP} never served a website outside this platform`,
  );
  await expect(move()).toHaveCount(0);
  await details().click();
  await expect(fact("History of the address")).toHaveText("Unknown");
  await expectAccessible(page, "checkout-origins");

  const api = await adminApi(request);
  const refused = await api.post("/checkout-origins/history", { origin, attestation_version: 1 });
  expect(refused.status()).toBe(409);
  expect(await refused.json()).toMatchObject({ code: "platform_hostname" });

  await row().getByRole("button", { name: "Confirm the domain's history" }).click();
  await expect(dialog()).toContainText(`You got ${SHOP} from the platform.`);
  await expect(dialog()).toContainText(
    `Confirming does not move the checkout. It stays at checkout.${SHOP} until`,
  );
  await expect(dialog().getByRole("checkbox")).toHaveCount(0);
  await expectAccessible(page, "checkout-origins-confirm");
  await tabTo(page, dialog().getByRole("button", { name: "Confirm the domain's history" }));
  await page.keyboard.press("Enter");
  await expect(dialog()).toBeHidden();
  await expect(fact("History of the address")).toHaveText("Address from the platform");
  await expect(row()).toContainText(
    `It is confirmed that ${SHOP} never served a website outside this platform.`,
  );
  await expect(row()).toContainText(SEPARATE);
});

test("an own domain needs the statement in full", async ({ request }) => {
  const own = `shop-${run}.example.cz`;
  sql(`INSERT INTO platform.domains (hostname, tenant_id, market_id, is_primary, verified_at)
    SELECT '${own}', tenant_id, market_id, false, now() FROM platform.domains
    WHERE hostname = '${SHOP}'`);
  await page.reload();
  const mine = page
    .getByRole("main")
    .getByRole("listitem")
    .filter({ has: page.getByRole("heading", { name: own, exact: true }) });
  await mine.getByText("Show technical details").click();
  await mine.getByRole("button", { name: "Confirm the domain's history" }).click();
  const box = dialog().getByRole("checkbox", { name: ATTESTATION });
  await dialog().getByRole("button", { name: "Confirm the domain's history" }).click();
  await expect(dialog().getByRole("alert")).toContainText("Tick the statement");
  await tabTo(page, box);
  await page.keyboard.press("Space");
  await expect(box).toBeChecked();
  await dialog().getByRole("button", { name: "Confirm the domain's history" }).click();
  await expect(dialog()).toBeHidden();
  await expect(mine.locator("dt", { hasText: "Confirmed" }).locator("+ dd")).toContainText(
    "statement no. 1",
  );
  const list = (await (await (await adminApi(request)).get("/checkout-origins")).json()) as {
    items: { origin: string; history: string }[];
  };
  expect(list.items.find((o) => o.origin === `https://${own}`)?.history).toBe(
    "merchant_attested_never_served",
  );
});

test("an unready platform says so and refuses the switch to same-origin", async ({ request }) => {
  test.skip(READY, "the API runs with SAME_ORIGIN_CHECKOUT_READY=1");
  await expect(row()).toContainText("The platform cannot run the checkout there yet.");
  await expect(move()).toHaveCount(0);
  const api = await adminApi(request);
  const refused = await api.post("/checkout-origins/mode", { origin, mode: "same_origin" });
  expect(refused.status()).toBe(409);
  expect(await refused.json()).toMatchObject({ code: "checkout_not_ready" });
  await expect(row()).toContainText(SEPARATE);
});

test("isolated -> same-origin -> isolated, each switch revoking the open checkout", async ({
  request,
}) => {
  test.skip(!READY, "needs an API started with SAME_ORIGIN_CHECKOUT_READY=1");
  variant = await sellable(request);

  const first = await openCheckout();
  await switchMode(SHOP);
  await expect(row()).toContainText(HERE);
  expect(await first.status(), "the checkout from before the switch is revoked").toBe(404);

  const second = await openCheckout();
  await switchMode(`checkout.${SHOP}`);
  await expect(row()).toContainText(SEPARATE);
  expect(await second.status(), "the checkout from before the rollback is revoked").toBe(404);
});
