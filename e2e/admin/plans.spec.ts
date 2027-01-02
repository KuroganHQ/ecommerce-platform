import { expect, type Page, test } from "@playwright/test";
import { admin, type Json, type Shop } from "./mock-shop.ts";
import { dockerExec, expectAccessible, newShop, run, sql, tooWide } from "./support.ts";

const inDays = (n: number) => new Date(Date.now() + n * 86_400_000 - 60_000).toISOString();
const limits = (products: number, staff: number, markets: number, emails: number, ai: number) => ({
  products,
  staff,
  markets,
  emails,
  ai_tokens: ai,
  experiments: products > 1_000 ? null : 2,
  theme_code: products > 1_000,
});
const launch = limits(1_000, 3, 3, 5_000, 2_000_000);
const plans = [
  {
    plan: "launch",
    czk: { month: 59_000, year: 590_000 },
    eur: { month: 2_400, year: 24_000 },
    limits: launch,
  },
  {
    plan: "grow",
    czk: { month: 119_000, year: 1_190_000 },
    eur: { month: 4_900, year: 49_000 },
    limits: limits(10_000, 10, 10, 25_000, 8_000_000),
  },
  {
    plan: "scale",
    czk: { month: 239_000, year: 2_390_000 },
    eur: { month: 9_900, year: 99_000 },
    limits: limits(25_000, 25, 25, 100_000, 20_000_000),
  },
];
const trial = limits(10_000, 10, 10, 200, 2_000_000);

const overview = (more: Json = {}) => ({
  configured: true,
  shop: { state: "trial", ends_at: inDays(21) },
  subscription: null,
  has_account: false,
  checkout_open: false,
  first_payment_at: inDays(21),
  limits: trial,
  usage: {
    products: 1_240,
    staff: 2,
    markets: 1,
    emails: 190,
    ai_tokens: 120_000,
    experiments: 1,
    theme_code: false,
  },
  plans,
  fits: "grow",
  currency: "CZK",
  ...more,
});
const paid = (status: string, more: Json = {}) => ({
  plan: "launch",
  status,
  amount_minor: 59_000,
  currency: "CZK",
  interval: "month",
  current_period_end: inDays(12),
  cancel_at_period_end: false,
  open: true,
  ...more,
});

async function shopWith(page: Page, billing: Json, more: Partial<Shop> = {}, locale = "en") {
  const { answer, ...rest } = more;
  return admin(
    page,
    {
      answer: async (path) => {
        if (/^(GET \/admin\/v1\/billing|POST \/admin\/v1\/billing\/refresh)$/.test(path))
          return { status: 200, json: billing };
        if (path === "GET /admin/v1/plan")
          return { status: 200, json: { shop: billing.shop, limits: billing.limits } };
        return answer?.(path);
      },
      ...rest,
    },
    locale,
  );
}

const giveTheStandInItsPrices = () => {
  dockerExec("api", ["/usr/local/bin/api", "admin", "sync-plans"]);
};
test.beforeAll(giveTheStandInItsPrices);

test("a shop tries everything, pays and ends its plan", async ({ browser }) => {
  const slug = `plans-${run}`;
  const page = await newShop(browser, slug);
  const trialEnds = (days: number) =>
    sql(
      `UPDATE platform.tenants SET plan = 'trial', lapsed_at = NULL,
         trial_ends_at = now() + interval '${days} days' WHERE slug = '${slug}'`,
    );
  trialEnds(20);
  await page.goto("/billing");
  const main = page.getByRole("main");
  await expect(main.getByText(/^Free until /)).toBeVisible();
  await expect(main.getByText("Fits your shop")).toBeVisible();

  await main.getByRole("button", { name: "Choose Grow" }).click();
  await expect(page.getByRole("heading", { name: "Stripe (test)" })).toBeVisible();
  await expect(page.getByText("Grow, 1190 CZK a month")).toBeVisible();
  await page.getByRole("button", { name: "Pay, but the message gets lost" }).click();
  await expect(main.getByText("Thank you. Your plan is Grow.")).toBeVisible();
  await expect(main.getByText(/^CZK\s?1,190 a month without VAT$/)).toBeVisible();
  await expect(main.getByText(/^First payment on .* Until then you pay nothing\.$/)).toBeVisible();

  await main.getByRole("button", { name: "Change plan, card or cancel" }).click();
  await page.getByRole("button", { name: "Change to Scale, 2390 CZK a month" }).click();
  await expect(main.getByRole("heading", { name: "Scale", level: 2 })).toBeVisible();

  await main.getByRole("button", { name: "Change plan, card or cancel" }).click();
  await page.getByRole("button", { name: "Let the period end now" }).click();
  await expect(main.getByText(/^Free until /), "the rest of the trial is kept").toBeVisible();

  trialEnds(-3);
  await page.goto("/");
  await expect(main.getByText(/^Your shop closes for customers on /)).toBeVisible();
  await main.getByRole("link", { name: "See the plans" }).click();
  await expect(main.getByRole("button", { name: "Choose Launch" })).toBeVisible();
  await expect(main.getByText("You pay today. You can cancel at any time.")).toBeVisible();
  await page.context().close();
});

test("the page says what a shop has, what it costs and what comes next", async ({ page }) => {
  await shopWith(page, overview());
  await page.goto("/billing");
  const main = page.getByRole("main");
  await expect(main.getByText("21 days left.")).toBeVisible();
  await expect(main.getByText("190 of 200")).toBeVisible();
  const cards = main.getByRole("region", { name: "Plans" }).getByRole("listitem");
  await expect(cards).toHaveCount(3);
  await expect(cards.nth(0)).toContainText("you have 1,240");
  await expect(cards.nth(0)).toContainText("2 a month");
  await expect(cards.nth(1)).toContainText("no limit");
  await expect(cards.nth(1)).toContainText("4×");
  await expect(main.getByRole("paragraph").filter({ hasText: "AI help this month" })).toHaveText(
    "AI help this month6%",
  );
  const always = main.getByRole("region", { name: "In every plan" });
  await expect(always.getByRole("heading", { level: 3 })).toHaveCount(6);
  await expect(always).toContainText("no share of your sales");
  await expect(cards.nth(1)).toContainText("Fits your shop");
  await expect(cards.nth(1)).toContainText("1,190");
  await main.getByText("Yearly", { exact: true }).click();
  await expect(cards.nth(1)).toContainText("without VAT, ");
  await main.getByText("€", { exact: true }).click();
  await expect(cards.nth(1)).toContainText("€490");
  await expectAccessible(page, "your plan");
});

test("a paying shop has one way to change its plan and sees which one would do", async ({
  page,
}) => {
  const shop = { state: "subscribed", plan: "scale" };
  const subscription = paid("active", { plan: "scale", amount_minor: 239_000 });
  await shopWith(page, overview({ shop, subscription, has_account: true }));
  await page.goto("/billing");
  const cards = page.getByRole("region", { name: "Plans" }).getByRole("listitem");
  await expect(cards.nth(1)).toContainText("Fits your shop");
  await expect(cards.nth(2)).toContainText("Your plan");
  await expect(cards.getByRole("button")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Change plan, card or cancel" })).toHaveCount(1);
  await expectAccessible(page, "a paying shop");
});

test("the invoices stay in reach after a plan has ended", async ({ page }) => {
  const shop = { state: "grace", closes_at: inDays(9) };
  const subscription = paid("canceled", { open: false, current_period_end: null });
  await shopWith(page, overview({ shop, subscription, limits: launch, has_account: true }), {
    answer: async (path) =>
      path === "POST /admin/v1/billing/portal"
        ? { status: 200, json: { url: "/billing?portal=done" } }
        : undefined,
  });
  await page.goto("/billing");
  await page.getByRole("button", { name: "Invoices and card" }).click();
  await expect(page).toHaveURL(/portal=done/);
});

const STATES: [string, Json, RegExp][] = [
  [
    "a failed payment",
    { shop: { state: "subscribed", plan: "launch" }, subscription: paid("past_due") },
    /The last payment did not go through\. We will try again/,
  ],
  [
    "an end that is set",
    {
      shop: { state: "subscribed", plan: "launch" },
      subscription: paid("active", { cancel_at_period_end: true }),
    },
    /is not renewed\. Until then nothing changes/,
  ],
  [
    "an unpaid plan",
    { shop: { state: "grace", closes_at: inDays(9) }, subscription: paid("unpaid") },
    /Pay it and your plan goes on/,
  ],
  [
    "a closed shop",
    { shop: { state: "closed", closed_at: inDays(-2) }, first_payment_at: null },
    /Choose a plan and the shop opens again at once/,
  ],
  [
    "a shop without limits",
    { shop: { state: "managed" }, limits: null },
    /There is no plan to pay for/,
  ],
];
for (const [name, state, said] of STATES)
  test(`the page speaks plainly about ${name}`, async ({ page }) => {
    await shopWith(page, overview({ limits: launch, ...state }));
    await page.goto("/billing");
    await expect(page.getByRole("main").getByText(said)).toBeVisible();
    await expectAccessible(page, name);
  });

for (const locale of ["cs", "sk", "en"])
  test(`the plans fit a phone (${locale})`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await shopWith(page, overview(), {}, locale);
    await page.goto("/billing");
    await expect(page.getByRole("main").getByText("Scale", { exact: true })).toBeVisible();
    expect(await tooWide(page)).toEqual([]);
  });

test("a refusal names the plan, and only the owner is sent to it", async ({ page }) => {
  const plan = { what: "staff", used: 3, allowed: 3, needed: 1, plan: "grow" };
  const shop = await shopWith(
    page,
    overview({ limits: launch, shop: { state: "subscribed", plan: "launch" } }),
    {
      answer: async (path) => {
        if (path === "POST /admin/v1/staff/invitations")
          return { status: 402, json: { code: "plan_limit_reached", plan } };
        if (path === "GET /admin/v1/staff") return { status: 200, json: { items: [] } };
        return undefined;
      },
    },
  );
  const invite = async () => {
    await page.goto("/staff");
    await page.getByRole("button", { name: "Invite member" }).first().click();
    const dialog = page.getByRole("dialog");
    await dialog.getByLabel("Email").fill("new@example.test");
    await dialog.getByRole("button", { name: /invit/i }).click();
    return dialog.getByRole("alert");
  };
  const said = "Your plan allows 3 people with access and you have 3. The Grow plan allows it.";
  await expect(await invite()).toContainText(said);
  await expect(page.getByRole("dialog").getByRole("link")).toHaveAttribute("href", "/billing");
  shop.role = "admin";
  await expect(await invite()).toContainText("The owner of the shop can change the plan.");
  await expect(page.getByRole("dialog").getByRole("link")).toHaveCount(0);
});

test("the last week of the trial and the tests of the plan are said where people work", async ({
  page,
}) => {
  const ending = { state: "trial", ends_at: inDays(5) };
  await shopWith(page, overview({ shop: ending, limits: launch }));
  await page.goto("/experiments");
  const main = page.getByRole("main");
  await expect(main.getByText("Your free trial ends in 5 days.")).toBeVisible();
  await expect(main.getByText("A/B tests your plan lets you start in a month: 2.")).toBeVisible();
  await expectAccessible(page, "tests of the plan");
});

test("a newsletter that had no room says both numbers and stays a draft", async ({ page }) => {
  const campaign = {
    id: "0193d1f0-0000-7000-8000-0000000d0001",
    name: "Autumn news",
    segment_id: null,
    content: { cs: { subject: "Podzim", preheader: "", blocks: [] } },
    status: "draft",
    scheduled_at: null,
    started_at: null,
    finished_at: null,
    created_at: inDays(-1),
    updated_at: inDays(0),
    stats: {},
    refused: { needs: 1_200, left: 300 },
  };
  await shopWith(page, overview({ limits: launch }), {
    answer: async (path) => {
      if (path.endsWith(`/campaigns/${campaign.id}`)) return { status: 200, json: campaign };
      if (path.endsWith("/segments")) return { status: 200, json: { items: [] } };
      return undefined;
    },
  });
  await page.goto(`/marketing/campaigns/${campaign.id}`);
  const main = page.getByRole("main");
  await expect(main.getByText("The newsletter was not sent")).toBeVisible();
  await expect(main.getByText(/1,200 recipients and your plan had 300 emails left/)).toBeVisible();
  await expect(main.getByRole("link", { name: "See the plans" })).toBeVisible();
});

for (const [name, state, said] of [
  ["waits", { status: "scheduled", scheduled_at: inDays(3) }, /returns to your drafts/],
  ["was not sent", { status: "draft", stopped_by_closing: true }, /closed when its time came/],
  [
    "was cut short",
    { status: "cancelled", stopped_by_closing: true },
    /some people did not get it/,
  ],
] as [string, Json, RegExp][])
  test(`a newsletter that ${name} because the shop is closed says so`, async ({ page }) => {
    const campaign = {
      id: "0193d1f0-0000-7000-8000-0000000d0002",
      name: "Winter news",
      segment_id: null,
      content: { cs: { subject: "Zima", preheader: "", blocks: [] } },
      scheduled_at: null,
      started_at: null,
      finished_at: null,
      created_at: inDays(-20),
      updated_at: inDays(0),
      stats: {},
      refused: null,
      stopped_by_closing: false,
      ...state,
    };
    const closed = { state: "closed", closed_at: inDays(-2) };
    await shopWith(page, overview({ shop: closed, limits: launch }), {
      answer: async (path) => {
        if (path.endsWith(`/campaigns/${campaign.id}`)) return { status: 200, json: campaign };
        if (path.endsWith("/segments")) return { status: 200, json: { items: [] } };
        return undefined;
      },
    });
    await page.goto(`/marketing/campaigns/${campaign.id}`);
    const main = page.getByRole("main");
    await expect(main.getByText(said)).toBeVisible();
    await expectAccessible(page, `a newsletter that ${name}`);
  });
