import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, hold, mainMenu, signInOwner } from "./support";

let page: Page;

test.beforeAll(async ({ browser }) => {
  page = await signInOwner(browser);
  page.setDefaultTimeout(8_000);
  await expect(mainMenu(page)).toBeVisible();
});

test.afterAll(async () => {
  await page.close();
});

const main = () => page.getByRole("main");
const add = () => main().getByRole("button", { name: "Add filter" });
const panel = () => page.getByRole("dialog");

const box = () => main().locator("tbody [id$=-control]").first();

const places = () =>
  Promise.all(
    [main().getByRole("searchbox"), add(), panel(), main().getByRole("table")].map((part) =>
      part.evaluate((el) => {
        const { x, y, width } = el.getBoundingClientRect();
        return { x, y: y + scrollY, width };
      }),
    ),
  );

test("choosing filters moves neither the search, the button, the open panel nor the table", async () => {
  await page.goto("/orders");
  await expect(main().getByRole("table")).toBeVisible();
  await add().click();
  await panel().getByRole("tab", { name: "Payment method" }).click();
  const before = await places();

  await panel().getByText("Cash on delivery").click();
  await expect(main().getByRole("button", { name: "Remove filter: Payment method" })).toBeVisible();
  await expect(main().getByRole("button", { name: "Save view" })).toBeVisible();
  expect(await places()).toEqual(before);

  await panel().getByRole("tab", { name: "Market" }).click();
  await panel().getByText("Česko").click();
  await expect(main().getByRole("button", { name: "Remove filter: Market" })).toBeVisible();
  expect(await places()).toEqual(before);
});

test("the rows stay on the page while the next ones load", async () => {
  await page.goto("/orders");
  await expect(main().getByRole("table")).toBeVisible();
  await add().click();
  await panel().getByRole("tab", { name: "Payment method" }).click();
  const orders = await hold(page, "**/admin/v1/orders?*", "GET");
  await panel().getByText("Cash on delivery").click();
  await orders.asked();
  await expect(main().locator("[aria-live=polite]", { hasText: "Loading" })).toBeAttached();
  await panel().getByRole("button", { name: "Done" }).click();
  await expect(main().locator("table")).toBeVisible();
  await box().click({ force: true });
  await expect(main().getByText(/^\d+ selected/)).toHaveCount(0);

  orders.answer();
  await expect(main().locator("[inert]")).toHaveCount(0);
  await box().click({ force: true });
  await expect(main().getByText(/^1 selected/)).toBeVisible();
  await page.unrouteAll({ behavior: "wait" });
});

test("on a phone held sideways the whole filter panel is on the screen", async () => {
  await page.setViewportSize({ width: 568, height: 320 });
  for (const path of ["/orders", "/inventory"]) {
    await page.goto(path);
    await add().click();
    await expect(panel().getByRole("button", { name: "Done" })).toBeInViewport({ ratio: 1 });
  }
  await page.setViewportSize({ width: 1280, height: 860 });
});

test("a date that is being typed survives a search that lands meanwhile", async () => {
  await page.goto("/orders");
  await add().click();
  await panel().getByRole("tab", { name: "Order date" }).click();
  const from = panel().getByLabel("From", { exact: true });
  await from.fill("2026-01-02");
  await main()
    .getByRole("searchbox")
    .evaluate((el: HTMLInputElement) => {
      el.value = "1001";
      el.dispatchEvent(new InputEvent("input", { bubbles: true }));
    });
  await expect(page).toHaveURL(/q=1001/);
  await expect(from).toHaveValue("2026-01-02");
});

test("a chip opens the panel on its own filter", async () => {
  await page.goto("/orders?payment_method=cod");
  await main().getByRole("button", { name: "Payment method: Cash on delivery" }).click();
  await expect(panel().getByRole("tab", { name: "Payment method" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(panel().getByRole("checkbox", { name: "Cash on delivery" })).toBeChecked();
  await expectAccessible(page, "orders with an open filter");
});

for (const path of [
  "/orders",
  "/products",
  "/home-page",
  "/settings/modules",
  "/settings/payments",
])
  test(`everything that can be clicked on ${path} has a pointer`, async () => {
    await page.goto(path);
    await expect(main().getByRole("heading", { level: 1 })).toBeVisible();
    await expect(main().getByRole("button").first()).toBeVisible();
    const others = await page.evaluate(() =>
      Array.from(
        document.querySelectorAll<HTMLElement>(
          "a[href], button, select, summary, input[type=checkbox] ~ div label, input[type=radio], input[type=file]",
        ),
      )
        .filter(
          (el) =>
            el.checkVisibility() && !el.closest(":disabled, [aria-disabled=true], [data-disabled]"),
        )
        .filter((el) => getComputedStyle(el).cursor !== "pointer")
        .map((el) => `${el.tagName} ${el.getAttribute("aria-label") ?? el.innerText}`),
    );
    expect(others).toEqual([]);
  });
