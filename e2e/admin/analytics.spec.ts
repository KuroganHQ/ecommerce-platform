/**
 * WP14 acceptance: the analytics dashboard (Reports). A new shop shows the empty state and working range
 * controls; the seeded demo shop (`make seed`) shows sales after an order is placed, the change
 * against the period before, that the funnel covers consenting visitors only (A20), charts with
 * text alternatives, and passes axe.
 */

import { expect, type Page, type Route, test } from "@playwright/test";
import { checkoutReady } from "../checkout/support";
import { rateHeaders, testContext } from "../rate-client";
import { createTenant, expectAccessible, magicLink, openPage, run, useEnglish } from "./support.ts";

const port = process.env.HTTP_PORT ?? "8080";
const SK = `http://demo-sk.localhost:${port}`;
const checkoutOf = (shop: string) => shop.replace("://", "://checkout.");

async function signIn(page: Page, email: string): Promise<void> {
  await useEnglish(page);
  const since = new Date(Date.now() - 1000);
  await page.goto("/login");
  await page.getByLabel("Email").fill(email);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await page.goto(await magicLink(email, since));
  await expect(page.getByRole("heading", { name: "Home" })).toBeVisible();
  await openPage(page, "Analytics");
  await expect(page).toHaveURL("/analytics");
  await expect(page.getByRole("heading", { name: "Reports", level: 1 })).toBeVisible();
}

/** A paid SK order through the storefront (minimal copy of e2e/checkout/orders.spec.ts). */
async function placeSkOrder(page: Page): Promise<void> {
  await page.context().addCookies([{ name: "consent", value: "", url: SK }]);
  await page.goto(`${SK}/`);
  const model = (await (
    await page.request.get(`${SK}/_p/public/pages/product/tricko-oversize`, {
      headers: rateHeaders(page),
    })
  ).json()) as { product: { variants: { id: string }[] } };
  let added = 0;
  for (const v of model.product.variants) {
    const res = await page.request.post(`${SK}/_p/cart/lines`, {
      headers: { origin: SK, ...rateHeaders(page) },
      data: { variant_id: v.id, quantity: 1 },
    });
    added = res.status();
    if (added !== 409) break;
  }
  expect(added).toBe(200);
  await Promise.all([
    page.waitForURL(`${checkoutOf(SK)}/`),
    page.evaluate(() => {
      const form = document.createElement("form");
      form.method = "post";
      form.action = "/_p/checkout/start";
      document.body.append(form);
      form.submit();
    }),
  ]);
  await checkoutReady(page);
  await page.locator('input[autocomplete="email"]').fill(`analytics-${run}@example.test`);
  await page.locator('input[autocomplete="name"]').fill("Jana Nováková");
  await page.locator('input[autocomplete="street-address"]').fill("Dlhá 12");
  await page.locator('input[autocomplete="postal-code"]').fill("811 01");
  await page.locator('input[autocomplete="address-level2"]').fill("Bratislava");
  await page.getByRole("radio", { name: /Packeta – na adresu/ }).check();
  await page.getByRole("radio", { name: /Testovacia platba/ }).check();
  for (const label of [/^Súhlasím s obchodn/, /^Beriem na vedomie/]) {
    const box = page.getByRole("checkbox", { name: label });
    if (!(await box.isChecked())) await page.getByText(label).click();
    await expect(box).toBeChecked();
  }
  await page.getByRole("button", { name: "Objednať s povinnosťou platby" }).click();
  await page.waitForURL(/\/_p\/fake-pay\//);
  await page.getByRole("button", { name: "Pay", exact: true }).click();
  await page.waitForURL(/\/o\/[0-9a-f]{64}$/);
}

const REPORT = "**/admin/v1/analytics/dashboard*";
type Report = {
  sales: { currency: string; revenue_minor: number; orders: number; aov_minor: number }[];
  previous: {
    sales: Report["sales"];
    page_requests: number;
    consented_sessions: number;
    conversion_rate: number | null;
  };
  traffic: { page_requests: number; consented_sessions: number; conversion_rate: number | null };
  [key: string]: unknown;
};

/** The real report with a few changed numbers: visits depend on what else ran in this shop. */
const changed = (change: (d: Report) => void) => async (route: Route) => {
  const response = await route.fetch();
  const d = (await response.json()) as Report;
  change(d);
  await route.fulfill({ response, json: d });
};
const withVisits = changed((d) => {
  d.traffic = {
    ...d.traffic,
    page_requests: 900,
    consented_sessions: 200,
    conversion_rate: 0.05,
  };
  d.web_vitals = [{ template: "home", metric: "LCP", p75: 1840, samples: 300 }];
});

const stat = (page: Page, region: string, name: string) =>
  page
    .getByRole("region", { name: region, exact: true })
    .locator("dl > div")
    .filter({ has: page.getByRole("term").filter({ hasText: new RegExp(`^${name}$`) }) });

test("the numbers say how they changed against the period before", async ({ page }) => {
  await page.route(
    REPORT,
    changed((d) => {
      d.sales = [{ currency: "CZK", revenue_minor: 150_000, orders: 6, aov_minor: 25_000 }];
      d.previous.sales = [
        { currency: "CZK", revenue_minor: 100_000, orders: 8, aov_minor: 12_500 },
        { currency: "EUR", revenue_minor: 5_000, orders: 1, aov_minor: 5_000 },
      ];
      d.previous.page_requests = 0;
      d.previous.consented_sessions = 0;
      d.traffic = { ...d.traffic, page_requests: 40, consented_sessions: 0, conversion_rate: null };
    }),
  );
  await signIn(page, "owner@lnen.example");
  await expect(
    page.getByText(
      /^.+ – .+, compared with .+ – .+\. A day starts at 1:00 Central European time, in summer at 2:00\.$/,
    ),
  ).toBeVisible();
  await expect(stat(page, "Sales", "Revenue").first()).toContainText("+50% before: CZK 1,000.00");
  await expect(stat(page, "Sales", "Orders").first()).toContainText("-25% before: 8");
  await expect(stat(page, "Sales", "Revenue").nth(1)).toContainText("-100% before: €50.00");
  const opened = stat(page, "Visits and pages", "Opened pages");
  await expect(opened).toContainText("40");
  await expect(opened).not.toContainText(/before|%/);
  await expect(page.getByText(/^No opened page was counted in the time before/)).toBeVisible();
  await expect(
    page.getByText(/^No visit was counted, because visits are counted only for people who allow/),
  ).toBeVisible();
  await expect(page.getByRole("region", { name: "From a visit to a purchase" })).toHaveCount(0);
  await expectAccessible(page, "report with a comparison");

  await page.route(
    REPORT,
    changed((d) => {
      Object.assign(d.previous, { sales: [], page_requests: 0, consented_sessions: 0 });
    }),
  );
  await page.reload();
  await expect(page.getByText(/^There were no orders in the time before/)).toBeVisible();
  await expect(stat(page, "Sales", "Revenue").first()).not.toContainText("%");
});

test("sales and visits that fell to zero are compared, not hidden", async ({ page }) => {
  await page.route(
    REPORT,
    changed((d) => {
      Object.assign(d, {
        sales: [],
        daily_sales: [],
        top_products: [],
        top_searches: [],
        zero_result_searches: [],
        web_vitals: [],
      });
      Object.assign(d.traffic, { page_requests: 0, consented_sessions: 0, conversion_rate: null });
      d.previous = {
        ...d.previous,
        sales: [{ currency: "CZK", revenue_minor: 100_000, orders: 8, aov_minor: 12_500 }],
        page_requests: 900,
        consented_sessions: 200,
        conversion_rate: 0.04,
      };
    }),
  );
  await signIn(page, "owner@lnen.example");
  await expect(stat(page, "Sales", "Revenue")).toContainText("CZK 0.00");
  await expect(stat(page, "Sales", "Revenue")).toContainText("-100% before: CZK 1,000.00");
  await expect(stat(page, "Sales", "Average order value")).toContainText(
    /—\s*before: CZK\s125\.00$/,
  );
  await expect(stat(page, "Visits and pages", "Opened pages")).toContainText("-100% before: 900");
  await expect(stat(page, "Visits and pages", "Conversion rate")).toContainText(/—\s*before: 4%$/);
  await expect(page.getByText(/^No opened page was counted in this period\.$/)).toBeVisible();
  await expect(page.getByText("No data in this range")).toHaveCount(0);
});

test("a new shop shows the empty state; the range controls drive the URL", async ({ page }) => {
  const owner = `analytics-owner-${run}@example.test`;
  createTenant(`an-${run}`, `Analytics ${run}`, owner);
  await signIn(page, owner);
  await expect(page.getByText("No data in this range")).toBeVisible();
  await expect(page.getByRole("link", { name: "Finish setting up the shop" })).toBeVisible();
  await expectAccessible(page, "dashboard empty");

  const period = page.getByLabel("Period");
  await expect(period).toHaveValue("30");
  const longer = page.getByRole("button", { name: "Try a longer period" });
  await longer.click();
  await expect(period).toHaveValue("90");
  await longer.click();
  await expect(period).toHaveValue("custom");
  await expect(longer).toHaveCount(0);
  await period.selectOption("7");
  await expect(page).toHaveURL(/range=7/);
  await expect(page.getByText("No data in this range")).toBeVisible();

  await period.selectOption("custom");
  await expect(page).toHaveURL(/from=\d{4}-\d{2}-\d{2}&to=\d{4}-\d{2}-\d{2}|to=.*from=/);
  await page.getByLabel("From").fill("2026-01-01");
  await page.getByLabel("To").fill("2026-01-31");
  await expect(page).toHaveURL(/from=2026-01-01/);
  await expect(page).toHaveURL(/to=2026-01-31/);
  // An inverted range is refused in the form, not sent to the API.
  await page.getByLabel("From").fill("2026-02-10");
  await expect(page.getByRole("alert")).toContainText("Choose a start on or before the end");
  await expect(page).toHaveURL(/from=2026-01-01/);
  await expectAccessible(page, "dashboard custom range");

  // The URL is shareable: reloading keeps the range.
  await page.reload();
  await expect(page.getByLabel("Period")).toHaveValue("custom");
  await expect(page.getByLabel("From")).toHaveValue("2026-01-01");

  await longer.click();
  await expect(page.getByLabel("From")).toHaveValue("2025-11-03");
  await expect(page.getByLabel("To")).toHaveValue("2026-01-31");
});

test("the demo shop dashboard shows sales, the consented-sessions funnel and passes axe", async ({
  browser,
}) => {
  const shopper = await (await testContext(browser, { locale: "sk-SK" })).newPage();
  await placeSkOrder(shopper);
  await shopper.context().close();

  const ctx = await testContext(browser);
  const page = await ctx.newPage();
  await page.route(REPORT, withVisits);
  await signIn(page, "owner@lnen.example");

  const sales = page.getByRole("region", { name: "Sales", exact: true });
  await expect(sales.getByText("Revenue", { exact: true }).first()).toBeVisible();
  await expect(sales.getByText("Average order value", { exact: true }).first()).toBeVisible();
  // Amounts are per currency: the paid SK order shows up in euros, never summed with CZK.
  await expect(sales.getByText(/€/).first()).toBeVisible();
  await expect(page.getByRole("img", { name: /Daily revenue \(EUR\)/ })).toBeVisible();

  const traffic = page.getByRole("region", { name: "Visits and pages" });
  await expect(traffic.getByText("Opened pages", { exact: true })).toBeVisible();
  await expect(traffic.getByText("Visits", { exact: true })).toBeVisible();

  const funnel = page.getByRole("region", { name: "From a visit to a purchase" });
  await expect(funnel).toBeVisible();
  await expect(funnel.getByText(/People who declined statistics are not counted/)).toBeVisible();
  await expect(funnel.getByRole("listitem")).toHaveCount(5);

  await expect(page.getByRole("region", { name: "Speed of the shop" })).toBeVisible();
  for (const fold of await page.locator("summary").filter({ hasText: "Show as table" }).all())
    await fold.click();
  await expectAccessible(page, "dashboard demo");

  // The market filter narrows the dashboard and lands in the URL.
  await page.getByLabel("Market").selectOption({ index: 1 });
  await expect(page).toHaveURL(/market=[0-9a-f-]{36}/);
  await expect(page.getByRole("region", { name: "Sales", exact: true })).toBeVisible();
  await page.getByLabel("Market").selectOption({ label: "All markets" });
  await expect(page).not.toHaveURL(/market=/);

  // Phone width: the filters and tiles stay usable.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(page.getByLabel("Period")).toBeVisible();
  await expect(sales).toBeVisible();
  await page.getByRole("button", { name: "Speed of the shop" }).click();
  await expect(page.getByRole("heading", { name: "Speed of the shop" })).toBeInViewport();
  await ctx.close();
});
