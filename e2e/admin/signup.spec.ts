import { expect, type Page, test } from "@playwright/test";
import { admin, type Json, market } from "./mock-shop.ts";
import { expectAccessible, tooWide } from "./support.ts";

const NEW_SHOP = "0193d1f0-0000-7000-8000-000000000009";
const STEPS = ["product", "payment", "delivery", "company", "legal_pages"].map((kind) => ({
  kind,
  need: kind === "company" || kind === "legal_pages" ? "law" : "checkout",
  gap: kind,
}));
const sold = { sales: [], page_requests: 0, consented_sessions: 0, conversion_rate: null };

const price = { month: 59_000, year: 590_000 };
const PLANS = [{ plan: "launch", czk: price, eur: price, limits: { products: 500 } }];

async function newcomer(page: Page, on: boolean, locale = "en") {
  let shops: Json[] = [];
  const reply = (json: Json, status = 200) => ({ status, json });
  const shop = await admin(
    page,
    {
      answer: async (path) => {
        if (path.endsWith(" /signup"))
          return on
            ? reply({ enabled: true, accepted: true, trial_days: 30, plans: PLANS })
            : reply({ code: "not_found" }, 404);
        if (path === "GET /admin/v1/me")
          return reply({
            user_id: "owner",
            email: "owner@lnen.example",
            is_superadmin: false,
            memberships: shops,
          });
        if (path === "POST /admin/v1/stores") {
          shops = [{ tenant_id: NEW_SHOP, name: "Dílna", slug: "dilna", role: "owner" }];
          return reply({ tenant_id: NEW_SHOP, hostname: "dilna.localhost" }, 201);
        }
        if (path.endsWith("/v1/todo"))
          return reply({
            orders_to_ship: 0,
            payment_exceptions: 0,
            withdrawals: 0,
            products_to_restock: 0,
            reviews: 0,
            first_steps: STEPS,
          });
        if (path.endsWith("/analytics/dashboard"))
          return reply({ ...sold, previous: sold, daily_sales: [], top_products: [] });
        if (path === "GET /admin/v1/markets") return reply({ items: [market], shop_url: null });
        return undefined;
      },
    },
    locale,
  );
  return shop;
}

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

test("somebody without a shop creates one and starts with its first steps", async ({ page }) => {
  const shop = await newcomer(page, true);
  await page.goto("/orders");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Create your shop");
  await expectAccessible(page, "create a shop");
  await page.getByLabel("Shop name").fill("Dílna");
  await page.getByLabel("Shop address").fill("dilna");
  await page.getByRole("button", { name: "Create shop" }).click();
  await expect(page).toHaveURL("/");
  const steps = page.getByRole("region", { name: "Before your first order" });
  await expect(steps.getByText("0 of 5 done")).toBeVisible();
  expect(shop.sent).toMatchObject([
    { path: "/admin/v1/stores", body: { name: "Dílna", slug: "dilna" } },
  ]);
});

for (const locale of ["cs", "sk", "en"])
  test(`the page for a new shop fits a phone (${locale})`, async ({ page }) => {
    await newcomer(page, true, locale);
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto("/");
    await expect(page.getByRole("textbox")).toHaveCount(2);
    expect(await tooWide(page)).toEqual([]);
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
