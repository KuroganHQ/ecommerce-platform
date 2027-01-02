import { expect, type Page, test } from "@playwright/test";
import { admin, type Json, market } from "./mock-shop.ts";
import { expectAccessible, tooWide } from "./support.ts";

const COUNTRIES = [
  { country: "CZ", name: "Česko", currency: "CZK", locale: "cs" },
  { country: "DE", name: "Deutschland", currency: "EUR", locale: "en" },
  { country: "PL", name: "Polska", currency: "PLN", locale: "en" },
  { country: "SK", name: "Slovensko", currency: "EUR", locale: "sk" },
];
const price = { month: 59_000, year: 590_000 };
const SIGNUP = {
  enabled: true,
  accepted: true,
  shop_domain: "shops.example",
  countries: COUNTRIES,
  trial_days: 30,
  plans: [{ plan: "launch", czk: price, eur: price, limits: { products: 500 } }],
};
const NEW_SHOP = "0193d1f0-0000-7000-8000-000000000009";
const STEPS = ["product", "payment", "delivery", "company", "legal_pages"].map((kind) => ({
  kind,
  need: kind === "company" || kind === "legal_pages" ? "law" : "checkout",
  gap: kind,
}));
const sold = { sales: [], page_requests: 0, consented_sessions: 0, conversion_rate: null };

async function newcomer(
  page: Page,
  on: boolean,
  locale = "en",
  usage: Json = { provider: "fake", tokens_used: 0, tokens_quota: 1000 },
) {
  let shops: Json[] = [];
  let movingFrom: unknown = null;
  const reply = (json: Json, status = 200) => ({ status, json });
  const shop = await admin(
    page,
    {
      answer: async (path) => {
        if (path.endsWith(" /signup"))
          return on ? reply(SIGNUP) : reply({ code: "not_found" }, 404);
        if (path === "GET /admin/v1/me")
          return reply({
            user_id: "owner",
            email: "owner@lnen.example",
            is_superadmin: false,
            memberships: shops,
          });
        if (path === "POST /admin/v1/stores") {
          if ((shop.sent.at(-1)?.body as Json | undefined)?.slug === "race")
            return reply({ code: "already_exists" }, 409);
          shops = [{ tenant_id: NEW_SHOP, name: "Dílna", slug: "dilna", role: "owner" }];
          movingFrom = (shop.sent.at(-1)?.body as Json | undefined)?.moving_from;
          return reply({ tenant_id: NEW_SHOP, hostname: "dilna.shops.example" }, 201);
        }
        if (path.endsWith("/v1/ai/usage")) return reply(usage);
        if (path.endsWith("/v1/ai/shop-start")) return reply({ proposal: null });
        if (path === "GET /admin/v1/imports") return reply({ items: [] });
        if (path.endsWith("/v1/todo"))
          return reply({
            orders_to_ship: 0,
            payment_exceptions: 0,
            withdrawals: 0,
            products_to_restock: 0,
            reviews: 0,
            first_steps: movingFrom
              ? [{ ...STEPS[0], gap: "bring_products", moving_from: movingFrom }, ...STEPS.slice(1)]
              : STEPS,
          });
        if (path.endsWith("/analytics/dashboard"))
          return reply({ ...sold, previous: sold, daily_sales: [], top_products: [] });
        if (path === "GET /admin/v1/markets") return reply({ items: [market], shop_url: null });
        return undefined;
      },
    },
    locale,
  );
  await page.route(/\/admin\/v1\/stores\/address\?/, (route) => {
    const slug = new URL(route.request().url()).searchParams.get("slug") ?? "";
    const headers = { "access-control-allow-origin": "*", "access-control-allow-headers": "*" };
    if (route.request().method() === "OPTIONS") return route.fulfill({ headers, status: 204 });
    if (slug === "admin")
      return route.fulfill({ headers, status: 422, json: { code: "reserved_slug" } });
    const json = { free: slug !== "dilna" };
    return route.fulfill({ headers, json });
  });
  return shop;
}

const address = (page: Page) => page.getByLabel("Shop address");

const signedOut = (page: Page) =>
  page.route("**/api/auth/token", (route) => route.fulfill({ status: 401, json: {} }));

test("a visitor asks for a link from the sign-in page", async ({ page }) => {
  const shop = await newcomer(page, true);
  await signedOut(page);
  await page.goto("/login");
  await page.getByRole("link", { name: "New here? Create a shop" }).click();
  await expect(page.getByText("30 days free, no card needed")).toBeVisible();
  await page.getByLabel("Email").fill("new@example.test");
  await expectAccessible(page, "signup");
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await expect(page.getByRole("status")).toContainText("new@example.test");
  expect(shop.sent).toMatchObject([{ path: "/signup", body: { email: "new@example.test" } }]);
});

test.describe("the form for a new shop", () => {
  test.use({ locale: "pl-PL" });

  test("suggests an address and says whether it is free", async ({ page }) => {
    await newcomer(page, true);
    await page.goto("/orders");
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Create your shop");
    await page.getByLabel("Shop name").fill("Dílna");
    await expect(address(page)).toHaveValue("dilna");
    await expect(address(page)).toHaveAccessibleDescription(/This address is taken/);
    await expect(address(page)).toHaveAttribute("aria-invalid", "true");
    await expectAccessible(page, "a taken address");

    await page.getByRole("button", { name: "Create shop" }).click();
    await expect(address(page)).toBeFocused();

    await page.getByLabel("Shop name").fill("Dílna u Lípy");
    await expect(address(page)).toHaveValue("dilna-u-lipy");
    await expect(page.getByRole("status")).toContainText("dilna-u-lipy.shops.example");
    await expect(page.getByRole("status")).toContainText("The address is free");

    await address(page).fill("Admin");
    await expect(address(page)).toHaveValue("admin");
    await expect(address(page)).toHaveAccessibleDescription(/cannot be used/);
    await page.getByLabel("Shop name").fill("Another name");
    await expect(address(page), "a typed address stays").toHaveValue("admin");
  });

  test("an address lost to somebody else is named only while it is in the field", async ({
    page,
  }) => {
    await newcomer(page, true);
    await page.goto("/");
    await page.getByLabel("Shop name").fill("Race");
    await page.getByRole("button", { name: "Create shop" }).click();
    await expect(page.getByRole("alert")).toContainText("This address is taken");
    await address(page).fill("race-brno");
    await expect(page.getByRole("status")).toContainText("The address is free");
    await expect(page.getByRole("alert")).toHaveCount(0);
  });

  test("starts in the merchant's country and opens the shop start", async ({ page }) => {
    const shop = await newcomer(page, true);
    await page.goto("/");
    const country = page.getByLabel("Country of your business");
    await expect(country).toHaveValue("PL");
    await expect(
      page.getByText("Currency: Polish Zloty. Language of the shop: English."),
    ).toBeVisible();
    await country.selectOption("SK");
    await expect(page.getByText("Currency: Euro. Language of the shop: Slovak.")).toBeVisible();
    await page.getByLabel("Shop name").fill("Dielňa");
    await address(page).fill("moja dielňa ");
    await expect(page.getByRole("status")).toContainText("moja-dielna.shops.example");
    await expectAccessible(page, "create a shop");
    await page.getByRole("button", { name: "Create shop" }).click();
    await expect(page).toHaveURL("/start");
    await expect(page.getByLabel("What do you sell, and to whom?")).toBeVisible();
    expect(shop.sent).toMatchObject([
      {
        path: "/admin/v1/stores",
        body: { name: "Dielňa", slug: "moja-dielna", country: "SK", moving_from: null },
      },
    ]);
  });
});

async function createShop(page: Page, answer: string) {
  await page.goto("/");
  await page.getByLabel("Shop name").fill("Workshop");
  await page.getByLabel("Country of your business").selectOption("DE");
  await page.getByRole("radio", { name: answer }).check();
  await page.getByRole("button", { name: "Create shop" }).click();
}

for (const [answer, from, leads] of [
  ["Shopify", "shopify", "/move?from=shopify"],
  ["Shoptet", "shoptet", "/move?from=shoptet"],
  ["WooCommerce", "woocommerce", "/move?from=woocommerce"],
  ["Yes, somewhere else", "other", "/imports"],
] as const)
  test(`a shop from elsewhere is brought over first (${answer})`, async ({ page }) => {
    const shop = await newcomer(page, true);
    await createShop(page, answer);
    await expect(page).toHaveURL(leads);
    expect(shop.sent).toMatchObject([{ body: { moving_from: from } }]);
    await page.goto("/");
    const next = page.locator('[aria-current="step"]');
    await expect(next).toContainText("You have a shop elsewhere");
    await expect(next.getByRole("link", { name: "Bring the products" })).toHaveAttribute(
      "href",
      leads,
    );
    await expect(page.getByRole("region", { name: "A shop from a short description" })).toHaveCount(
      0,
    );
  });

for (const [why, usage] of [
  ["AI is off", { provider: "disabled", tokens_used: 0, tokens_quota: 0 }],
  ["the allowance is used up", { provider: "anthropic", tokens_used: 10, tokens_quota: 10 }],
] as const)
  test(`a new shop starts with its first steps when ${why}`, async ({ page }) => {
    await newcomer(page, true, "en", usage);
    await createShop(page, "No, I'm starting");
    await expect(page).toHaveURL("/");
    const steps = page.getByRole("region", { name: "Before your first order" });
    await expect(steps.getByText("0 of 5 done")).toBeVisible();
    await expect(page.getByRole("region", { name: "A shop from a short description" })).toHaveCount(
      0,
    );
  });

for (const locale of ["cs", "sk", "en"])
  test(`the page for a new shop fits a phone (${locale})`, async ({ page }) => {
    await newcomer(page, true, locale);
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto("/");
    await expect(page.getByRole("textbox")).toHaveCount(2);
    await page.getByRole("textbox").first().fill("Nejdelší název obchodu, jaký si kdo vymyslí");
    await expect(page.getByRole("status")).toContainText(".shops.example");
    expect(await tooWide(page)).toEqual([]);
    await expectAccessible(page, `new shop on a phone, ${locale}`);
  });

test("with signup off there is no way to create a shop", async ({ page }) => {
  await newcomer(page, false);
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Sign out" })).toBeVisible();
  await expect(page.getByRole("textbox")).toHaveCount(0);
  await signedOut(page);
  const asked = page.waitForResponse("**/signup");
  await page.goto("/login");
  await asked;
  await expect(page.getByRole("button", { name: "Sign in", exact: true })).toBeVisible();
  await expect(page.getByRole("link", { name: "New here? Create a shop" })).toHaveCount(0);
});
