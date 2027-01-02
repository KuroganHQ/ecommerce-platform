import { expect, type Page, test } from "@playwright/test";
import { admin, id, type Json, market } from "./mock-shop.ts";
import { expectAccessible } from "./support.ts";

const SHOP = "https://dilna.example";
const SELLS = "https://sk.dilna.example";
const REQUIRED = ["product", "payment", "delivery", "company", "legal_pages"];
const GAPS: Json[] = [
  { kind: "product", need: "checkout", gap: "product" },
  { kind: "payment", need: "checkout", gap: "payment" },
  { kind: "delivery", need: "checkout", gap: "delivery" },
  { kind: "company", need: "law", gap: "company" },
  { kind: "legal_pages", need: "law", gap: "legal_pages" },
  { kind: "brand", need: "recommended", gap: "logo" },
  { kind: "domain", need: "recommended", gap: "domain" },
];
const without = (...done: string[]) =>
  GAPS.map((s) => (done.includes(s.kind as string) ? { ...s, gap: null } : s));

const sold = { sales: [], page_requests: 0, consented_sessions: 0, conversion_rate: null };
const report = {
  ...sold,
  from: "2026-12-01",
  to: "2026-12-30",
  previous: sold,
  daily_sales: [],
  top_products: [],
};

interface State {
  steps: Json[];
  waiting?: Json;
  role?: string;
  locale?: string;
}

async function home(page: Page, state: State) {
  const todo = () => ({
    orders_to_ship: 0,
    payment_exceptions: 0,
    withdrawals: 0,
    products_to_restock: 0,
    reviews: 0,
    ...state.waiting,
    first_steps: state.steps,
  });
  await admin(
    page,
    {
      role: state.role ?? "owner",
      answer: async (path) => {
        const json = path.endsWith("/v1/todo")
          ? todo()
          : path.endsWith("/v1/ai/usage")
            ? { provider: "fake", tokens_used: 0, tokens_quota: 1000 }
            : path.endsWith("/analytics/dashboard")
              ? report
              : path === "GET /admin/v1/markets"
                ? { items: [market], shop_url: SHOP }
                : undefined;
        return json && { status: 200, json };
      },
    },
    state.locale,
  );
  await page.goto("/");
  await expect(page.getByRole("main").getByRole("heading", { level: 2 }).last()).toBeVisible();
}

const steps = (page: Page) => page.getByRole("region", { name: "Before your first order" });
const recommended = (page: Page) => page.getByRole("region", { name: "Recommended" });
const current = (page: Page) => page.locator('[aria-current="step"]');

test("an empty shop opens the first step and lists the others", async ({ page }) => {
  await home(page, { steps: GAPS });
  await expect(page.getByText("Let's get your shop ready")).toBeVisible();
  await expect(steps(page).getByText("0 of 5 done")).toBeVisible();
  await expect(current(page)).toHaveCount(1);
  await expect(current(page).getByRole("heading")).toHaveText("First product on sale");
  await expect(current(page)).toContainText("One is enough to start");
  await expect(steps(page).getByRole("listitem")).toHaveCount(5);
  await expect(steps(page).getByRole("link", { name: /^Company/ })).toContainText(
    "Required by law",
  );
  await expect(recommended(page)).toContainText("You can sell without it.");
  await expect(recommended(page).getByRole("link")).toHaveCount(2);
  await expect(page.getByRole("region", { name: "Waiting for you" })).toHaveCount(0);
  await expect(
    page.getByRole("region", { name: "A shop from a short description" }).getByRole("link"),
  ).toHaveAttribute("href", "/start");
  await expectAccessible(page, "home of an empty shop");
  await current(page).getByRole("link", { name: "Add a product" }).click();
  await expect(page).toHaveURL("/products/new");
});

test("back on Home a finished step is checked and the next one opens", async ({ page }) => {
  const state: State = { steps: GAPS };
  await home(page, state);
  await current(page).getByRole("link").click();
  state.steps = without("product");
  await page.getByRole("link", { name: "Home", exact: true }).first().click();
  await expect(steps(page).getByText("1 of 5 done")).toBeVisible();
  await expect(current(page).getByRole("heading")).toHaveText("How customers pay you");
  const finished = steps(page).getByRole("listitem").first();
  await expect(finished).toHaveText("First product on sale: Done");
  await expect(finished.getByRole("link")).toHaveCount(0);
});

const comeBack = (page: Page) =>
  page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));

test("the first order placed in another tab ends the steps on the way back", async ({ page }) => {
  const state: State = { steps: GAPS };
  await home(page, state);
  state.steps = [];
  await comeBack(page);
  await expect(page.getByText("Hello, nothing is waiting for you")).toBeVisible();
  await expect(steps(page)).toHaveCount(0);
  let asked = 0;
  page.on("request", (r) => {
    if (r.url().endsWith("/v1/todo")) asked += 1;
  });
  await comeBack(page);
  await page.waitForTimeout(300);
  expect(asked, "a running shop does not ask again").toBe(0);
});

test("a delivery that cannot carry the product says so", async ({ page }) => {
  await home(page, {
    steps: without("product", "payment").map((s) =>
      s.kind === "delivery" ? { ...s, gap: "delivery_too_heavy" } : s,
    ),
  });
  await expect(current(page)).toContainText("None of your deliveries takes the weight");
  await expect(current(page).getByRole("link")).toHaveAttribute("href", "/settings/shipping");
});

test("a gap in one of several markets names it and opens it there", async ({ page }) => {
  const slovakia = { id: id("c", 7), name: "Slovakia" };
  await home(page, {
    steps: without("product").map((s) =>
      s.kind === "payment" ? { ...s, gap: "payment_test_only", market: slovakia } : s,
    ),
  });
  await expect(current(page)).toContainText("Only a test payment is on");
  await expect(current(page)).toContainText("This is about the market Slovakia.");
  await expect(current(page).getByRole("link")).toHaveAttribute(
    "href",
    `/settings/payments?market=${slovakia.id}`,
  );
});

test("a shop that can sell says so and offers the rest", async ({ page }) => {
  await home(page, {
    steps: [
      ...without(...REQUIRED, "brand"),
      { kind: "test_order", need: "recommended", gap: "test_order", shop_url: SELLS },
    ],
  });
  await expect(page.getByText("Your shop can sell.")).toBeVisible();
  await expect(steps(page)).toHaveCount(0);
  await expect(
    page.getByRole("main").getByRole("link", { name: "View shop", exact: true }),
  ).toHaveAttribute("href", SELLS);
  await expect(current(page).getByRole("heading")).toHaveText("Your own web address");
  await expect(recommended(page).getByRole("link", { name: /^Test order/ })).toHaveAttribute(
    "href",
    SELLS,
  );
  await expectAccessible(page, "home of a shop that can sell");
});

test("a running shop has no first steps", async ({ page }) => {
  await home(page, { steps: [] });
  await expect(page.getByText("Hello, nothing is waiting for you")).toBeVisible();
  await expect(steps(page)).toHaveCount(0);
  await expect(recommended(page)).toHaveCount(0);
  await expect(page.getByText("Your shop can sell.")).toHaveCount(0);
});

test("staff see only their steps, and who does the rest", async ({ page }) => {
  await home(page, { steps: GAPS, role: "staff" });
  await expect(steps(page).getByRole("listitem")).toHaveCount(1);
  await expect(steps(page).getByText("0 of 1 done")).toBeVisible();
  await expect(page.getByRole("link", { name: "Describe the shop" })).toHaveCount(0);
  await expect(recommended(page)).toHaveCount(0);

  await page.unrouteAll();
  await home(page, { steps: without("product"), role: "staff" });
  await expect(steps(page)).toContainText("The owner or an admin is getting the shop ready.");
  await expect(steps(page).getByRole("link")).toHaveText(["Look at the products"]);
  await expect(current(page)).toHaveCount(0);
  await expectAccessible(page, "home of a new shop for staff");
});

test("waiting work stays below the first steps", async ({ page }) => {
  await home(page, { steps: GAPS, waiting: { products_to_restock: 1 } });
  await expect(page.getByText("Let's get your shop ready")).toBeVisible();
  await expect(page.getByRole("main").getByRole("heading", { level: 2 })).toHaveText([
    "Before your first order",
    "A shop from a short description",
    "Recommended",
    "Waiting for you",
    "Last 30 days",
  ]);
});

test("the steps fit a phone in every language and work by keyboard", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  for (const [locale, title, action] of [
    ["cs", "Připravme váš obchod", "Přidat produkt"],
    ["sk", "Pripravme váš obchod", "Pridať produkt"],
    ["en", "Let's get your shop ready", "Add a product"],
  ] as const) {
    await page.unrouteAll();
    await home(page, { steps: GAPS, locale });
    await expect(page.getByText(title)).toBeVisible();
    const overflow = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(overflow, locale).toBe(0);
    await expectAccessible(page, `first steps on a phone, ${locale}`);
    await current(page).getByRole("link", { name: action }).focus();
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL("/products/new");
  }
});
