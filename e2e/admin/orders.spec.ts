import { expect, type Page, test } from "@playwright/test";
import {
  acceptAndPlace,
  CZ,
  choosePickupPoint,
  fakePay,
  fillContactAndAddress,
  newPage,
  type OrderModel,
  order as orderOf,
  toCheckout,
} from "../checkout/support";
import {
  assistant,
  eventually,
  expectAccessible,
  moreAction,
  openPage,
  run,
  signInOwner,
  sql,
} from "./support";

const ofDemo = "tenant_id = (SELECT id FROM platform.tenants WHERE slug = 'demo')";
const email = `orders-${run}@example.test`;
const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-/;

let page: Page;
let placed: OrderModel;
let id = "";

test.beforeAll(async ({ browser }) => {
  const shopper = await newPage(browser);
  await toCheckout(shopper, CZ, "tricko-henley", 2);
  await fillContactAndAddress(shopper, email);
  await choosePickupPoint(shopper, /Z-BOX Praha 1/);
  await shopper.getByRole("radio", { name: /Testovací platba/ }).check();
  await acceptAndPlace(shopper);
  const token = await fakePay(shopper, "Pay");
  placed = await orderOf(shopper, CZ, token);
  await shopper.context().close();
  id = sql(`SELECT id FROM orders WHERE ${ofDemo} AND number = ${Number(placed.number)}`);
  sql(`UPDATE orders SET notes = 'Ring twice, please' WHERE id = '${id}'`);
  await eventually(
    () =>
      sql(`SELECT count(*) FROM invoices WHERE order_id = '${id}' AND pdf_key IS NOT NULL`) === "1",
  );
  page = await signInOwner(browser);
  await expect(page.getByRole("heading", { name: "Home", level: 1 })).toBeVisible();
});

test.afterAll(async () => {
  await page.context().close();
});

const main = () => page.getByRole("main");
const rows = () => main().locator("tbody tr");
const story = () =>
  main()
    .getByRole("listitem")
    .filter({ has: page.locator("time") });
const tab = (name: string) => page.getByRole("tab", { name, exact: true });

const tooWide = () =>
  main().evaluate((root) =>
    Array.from(root.querySelectorAll("table, ul, dl, form"))
      .filter((el) => el.getClientRects().length > 0)
      .filter((el) => {
        const box = el.getBoundingClientRect();
        const frame = (el.closest("section") ?? root).getBoundingClientRect();
        return box.right > frame.right + 1 || el.scrollWidth > el.clientWidth + 1;
      })
      .map((el) => `${el.tagName} ${el.scrollWidth} px`),
  );

test("the list names the customer, the pieces and both states, and opens the order", async () => {
  await page.goto(`/orders?q=${placed.number}`);
  await expect(main().getByRole("status").filter({ hasText: "1 order" })).toBeVisible();
  const row = rows().first();
  await expect(row).toContainText("Jana Nováková");
  await expect(row).toContainText(email);
  await expect(row.getByRole("cell", { name: "2", exact: true })).toBeVisible();
  await expect(row).toContainText("Paid");
  await expect(row).toContainText("To ship");
  await row.click();
  await expect(page).toHaveURL(`/orders/${id}`);
});

test("each view keeps its address and shows only its orders", async () => {
  await page.goto("/orders");
  await tab("To ship").click();
  await expect(page).toHaveURL("/orders?to_ship=true");
  await expect(rows().filter({ hasText: placed.number })).toHaveCount(1);
  await tab("Unpaid").click();
  await expect(page).toHaveURL("/orders?unpaid=true");
  await expect(rows().filter({ hasText: placed.number })).toHaveCount(0);
  await expectAccessible(page, "unpaid orders");
  await page.goto(`/orders?exception=true&q=${placed.number}`);
  await expect(tab("Problems")).toHaveAttribute("aria-selected", "true");
  await expect(page.getByText("No orders found")).toBeVisible();
  await page.getByRole("button", { name: "Clear filters" }).click();
  await expect(page).toHaveURL("/orders?exception=true");
});

test("printing is offered only for selected orders", async () => {
  await page.goto(`/orders?q=${placed.number}`);
  const print = page.getByRole("button", { name: "Print labels" });
  await expect(rows()).toHaveCount(1);
  await expect(print).toHaveCount(0);
  await rows()
    .first()
    .getByRole("cell")
    .first()
    .click({ position: { x: 3, y: 3 } });
  await expect(page).toHaveURL(`/orders?q=${placed.number}`);
  await page.getByRole("checkbox", { name: `Select order ${placed.number}` }).focus();
  await page.keyboard.press("Space");
  await expect(print).toBeEnabled();
  await expect(page.getByText("1 selected (at most 100)")).toBeVisible();
  await expectAccessible(page, "selected orders");
  await page.getByRole("button", { name: "Clear selection" }).click();
  await expect(print).toHaveCount(0);
});

test("the order shows what was bought, by whom, its state and one next step", async () => {
  await page.goto(`/orders/${id}`);
  await expect(
    page.getByRole("heading", { name: `Order ${placed.number}`, level: 1 }),
  ).toBeVisible();
  const header = main().locator("header");
  await expect(header).toContainText("Paid");
  await expect(header).toContainText("To ship");
  await expect(header).toContainText("Jana Nováková");
  const item = rows().first();
  await expect(item.getByRole("link", { name: "Tričko Henley" })).toHaveAttribute(
    "href",
    /^\/products\//,
  );
  await expect
    .poll(() => item.locator("img").evaluate((img: HTMLImageElement) => img.naturalWidth))
    .toBeGreaterThan(0);
  await expect(item).toContainText("2 ×");
  await expect(main()).toContainText("Ring twice, please");
  await expect(main()).toContainText("Market: Česko");
  await expect(main()).not.toContainText(UUID);
  for (const absent of ["Shipments", "Refunds", "Withdrawals"])
    await expect(main().getByRole("heading", { name: absent, exact: true })).toHaveCount(0);
  await expectAccessible(page, "an order to ship");

  await header.getByRole("button", { name: "Start processing" }).click();
  await expect(header).toContainText("Being prepared");
  await header.getByRole("button", { name: "Create label" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Create label" }).click();
  await expect(header).toContainText("Label ready");
  await expect(main().getByRole("heading", { name: "Shipments", exact: true })).toBeVisible();
  await expect(header.getByRole("button", { name: "Mark shipped" })).toBeVisible();
  await expect(header.getByRole("button")).toHaveText([/Mark shipped/, /More actions/]);
  await page.getByRole("button", { name: "More actions", exact: true }).click();
  await expect(page.getByRole("menuitem")).toHaveText(["Cancel label", "Refund", "Cancel order"]);
  await page.keyboard.press("Escape");
});

test("the timeline tells the story in words, newest first, with notes", async () => {
  await page.goto(`/orders/${id}`);
  const timeline = story();
  await expect(timeline.last()).toContainText("Order placed");
  await expect(timeline.first()).toContainText("Label created");
  await expect(timeline.first()).toContainText("You");
  await main().getByLabel("Note").fill("Pack it as a gift");
  await main().getByRole("button", { name: "Add note" }).click();
  await expect(timeline.first()).toContainText("Pack it as a gift");
  await expect(main().getByLabel("Note")).toHaveValue("");
  await expect(main()).not.toContainText(/[{}]|_changed|legal_accepted/);
});

test("a payment problem is said in a sentence and settled from the row", async () => {
  sql(`UPDATE orders SET exception = 'duplicate_payment' WHERE id = '${id}'`);
  await page.goto(`/orders?exception=true&q=${placed.number}`);
  await expect(rows().first()).toContainText("Paid twice");
  await page.goto(`/orders/${id}`);
  await expect(main()).toContainText("The customer paid for the order twice.");
  await openPage(page, "Orders", "Payment exceptions");
  const row = main().getByRole("article").filter({ hasText: placed.number });
  await expect(row).toContainText("Jana Nováková");
  await expect(row).toContainText("The customer paid for the order twice.");
  await expect(row.getByRole("button", { name: "Return the money" })).toBeVisible();
  await expectAccessible(page, "payment problems");
  await row.getByRole("button", { name: "Mark as settled" }).click();
  await page.getByRole("dialog").getByLabel("What was done").fill("Agreed with the customer");
  await page.getByRole("dialog").getByRole("button", { name: "Mark as settled" }).click();
  await expect(row).toHaveCount(0);
  await page.goto(`/orders?q=${placed.number}`);
  await expect(rows().first()).not.toContainText("Paid twice");
  await page.goto(`/orders/${id}`);
  await expect(main().getByRole("listitem").filter({ hasText: "settled" })).toContainText(
    "Agreed with the customer",
  );
});

test("the reason of a cancellation stays with the order", async () => {
  await page.goto(`/orders/${id}`);
  await moreAction(page, "Cancel order");
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Reason").fill("Sold out");
  await expectAccessible(page, "cancel an order");
  await dialog.getByRole("button", { name: "Cancel order" }).click();
  await expect(main().locator("header")).toContainText("Cancelled");
  await expect(story().filter({ hasText: "Sold out" })).toHaveCount(1);
  await expect(main().getByRole("button", { name: "Create label" })).toHaveCount(0);
});

test("empty pages say what will appear and offer the first step", async () => {
  const empty = { items: [], next_cursor: null };
  await page.route(
    /\/admin\/v1\/(orders|withdrawals|bank-transactions|archived-orders)\?/,
    (route) => route.fulfill({ json: empty }),
  );
  await page.route("**/admin/v1/payment-exceptions", (route) =>
    route.fulfill({ json: { bank_transactions: [], orders: [] } }),
  );
  for (const [url, title, step] of [
    ["/orders", "No orders yet", main().getByRole("link", { name: "Go to products" })],
    ["/orders?to_ship=true", "Nothing to ship", undefined],
    ["/orders?unpaid=true", "Everything is paid", undefined],
    ["/orders?exception=true", "No problems", undefined],
    ["/withdrawals", "No returns to settle", undefined],
    ["/payments/exceptions", "Nothing waits for you", undefined],
    [
      "/payments/bank",
      "No bank transactions yet",
      main().getByRole("button", { name: "Import a statement" }),
    ],
    [
      "/data/archived-orders",
      "No archived orders",
      main().getByRole("link", { name: "CSV import" }),
    ],
  ] as const) {
    await page.goto(url);
    await expect(main().getByText(title, { exact: true })).toBeVisible();
    if (step) await expect(step).toBeVisible();
    await expectAccessible(page, `${url}, empty`);
  }
  await page.unrouteAll();
});

const PAGES = [
  "/orders",
  "/orders?unpaid=true",
  "/withdrawals",
  "/payments/exceptions",
  "/payments/bank",
  "/data/archived-orders",
];

test("on a phone no page of the orders scrolls sideways", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  for (const url of [...PAGES, `/orders/${id}`]) {
    await page.goto(url);
    await page.waitForLoadState("networkidle");
    await expect(main().getByRole("heading", { level: 1 })).toBeVisible();
    expect(await tooWide(), url).toEqual([]);
    expect(await page.evaluate(() => document.documentElement.scrollWidth), url).toBe(390);
  }
  await expectAccessible(page, "an order on a phone");
  await page.goto("/orders");
  await expect(rows().first()).toBeVisible();
  await expectAccessible(page, "orders on a phone");
  await page.setViewportSize({ width: 1280, height: 860 });
});

test("the views fit a phone in every language", async () => {
  for (const locale of ["cs", "sk", "en"]) {
    const phone = await page.context().newPage();
    await phone.setViewportSize({ width: 390, height: 844 });
    await phone.addInitScript((l) => localStorage.setItem("admin.locale", l), locale);
    await phone.goto("/orders");
    const views = phone.getByRole("tablist");
    await expect(views).toBeVisible();
    expect(await views.evaluate((el) => el.scrollWidth - el.clientWidth), locale).toBe(0);
    await phone.close();
  }
});

test("the pages fit beside the open assistant", async () => {
  await page.setViewportSize({ width: 1440, height: 900 });
  for (const url of [...PAGES, `/orders/${id}`]) {
    await page.goto(url);
    await page.waitForLoadState("networkidle");
    await page.getByRole("button", { name: "Assistant", exact: true }).click();
    await expect(assistant(page)).toBeVisible();
    expect(await tooWide(), url).toEqual([]);
  }
  await page.setViewportSize({ width: 1280, height: 860 });
});
