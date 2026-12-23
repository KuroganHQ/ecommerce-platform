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

  await moreAction(page, "Start processing");
  await expect(header).toContainText("Being prepared");
  await header.getByRole("button", { name: "Create label" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Create label" }).click();
  await expect(header).toContainText("Label ready");
  await expect(main().getByRole("heading", { name: "Shipments", exact: true })).toBeVisible();
  await expect(header.getByRole("button", { name: "Mark as shipped" })).toBeVisible();
  await expect(header.getByRole("button")).toHaveText([/Mark as shipped/, /More actions/]);
  await page.getByRole("button", { name: "More actions", exact: true }).click();
  await expect(page.getByRole("menuitem")).toHaveText([
    "Cancel label",
    "Refund",
    "Refresh",
    "Cancel order",
  ]);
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
  const second = sql(
    `INSERT INTO payment_attempts (tenant_id, order_id, method, status, amount_minor, currency, completed_at)
     SELECT tenant_id, id, 'fake', 'succeeded', 50000, 'CZK', now() FROM orders WHERE id = '${id}'
     RETURNING id`,
  ).split("\n")[0];
  sql(`UPDATE orders SET exception = 'duplicate_payment' WHERE id = '${id}'`);
  await page.goto(`/orders?exception=true&q=${placed.number}`);
  await expect(rows().first()).toContainText("Paid twice");
  await page.goto(`/orders/${id}`);
  const alert = "The customer paid twice. 500,00 Kč is still to be returned.";
  await expect(main().getByText(alert)).toBeVisible();
  await expect(main().getByRole("button", { name: "Return 500,00 Kč" })).toBeVisible();
  await openPage(page, "Orders", "Payment exceptions");
  const row = main().getByRole("article").filter({ hasText: placed.number });
  await expect(row).toContainText("Jana Nováková");
  await expect(row.getByText(alert)).toBeVisible();
  await expect(row.getByRole("button", { name: "Return 500,00 Kč" })).toBeVisible();
  await expectAccessible(page, "payment problems");
  sql(`INSERT INTO refunds (tenant_id, order_id, attempt_id, amount_minor, currency, status, created_by)
       SELECT tenant_id, order_id, id, amount_minor, currency, 'succeeded', 'test'
       FROM payment_attempts WHERE id = '${second}'`);
  await page.goto(`/orders/${id}`);
  await expect(main().getByText("The extra 500,00 Kč was sent back.")).toBeVisible();
  await expect(main().getByRole("button", { name: /^Return|settled/ })).toHaveCount(0);
  await page.goto("/payments/exceptions");
  await expect(row).toContainText("The extra 500,00 Kč was sent back.");
  await expect(row.getByRole("button", { name: /^Return/ })).toHaveCount(0);
  await row.getByRole("button", { name: "Mark as settled" }).click();
  await expect(page.getByRole("dialog")).toContainText("No money is returned.");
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

test("the filters and the selection say what they cover", async () => {
  await page.goto("/orders?to_ship=true");
  await expect(rows().first()).toBeVisible();
  const status = page.getByLabel("Status");
  await expect(status.locator("option").first()).toHaveText("Any order status");
  await status.selectOption("processing");
  await expect(rows().getByText("To ship")).toHaveCount(0);
  await page.goto(`/orders?q=${placed.number}`);
  await page.getByRole("checkbox", { name: "Select the 1 shown" }).focus();
  await page.keyboard.press("Space");
  await expect(page.getByText("1 selected (at most 100)")).toBeVisible();
});

test("an open order follows what happens elsewhere and keeps a note being written", async () => {
  await page.goto(`/orders/${id}`);
  const note = main().getByLabel("Note");
  await note.fill("Half a sentence");
  const elsewhere = (text: string) =>
    sql(`INSERT INTO order_events (tenant_id, order_id, kind, data, actor)
         SELECT tenant_id, id, 'note', '{"note": "${text}"}', 'colleague-1' FROM orders WHERE id = '${id}'`);
  elsewhere("Written meanwhile");
  await page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));
  await expect(story().first()).toContainText("Written meanwhile");
  await expect(story().first()).toContainText("Staff");
  await expect(note).toHaveValue("Half a sentence");
  elsewhere("Written later");
  await moreAction(page, "Refresh");
  await expect(story().first()).toContainText("Written later");
  await expect(note).toHaveValue("Half a sentence");
});

test("a pickup order names who collects it", async () => {
  await page.goto(`/orders/${id}`);
  const delivery = main()
    .locator("section")
    .filter({ has: page.getByRole("heading", { name: "Delivery", exact: true }) });
  await expect(delivery).toContainText("Z-BOX Praha 1");
  await expect(delivery.getByRole("heading", { name: "Recipient" })).toBeVisible();
  await expect(delivery).toContainText("Jana Nováková");
  await expect(delivery).toContainText("Dlouhá 12");
});

test("an active return leads the order, and its confirmation never changes to another one", async () => {
  const returned = sql(
    `SELECT id FROM orders o WHERE ${ofDemo} AND email LIKE '%@history.example.com'
       AND status = 'delivered' AND payment_status = 'paid' AND exception IS NULL
       AND NOT EXISTS (SELECT FROM withdrawals w WHERE w.order_id = o.id)
       AND (SELECT count(*) FROM order_lines l WHERE l.order_id = o.id) > 1
     ORDER BY id LIMIT 1`,
  );
  const declare = (position: number) =>
    sql(`WITH w AS (INSERT INTO withdrawals (tenant_id, order_id, email, locale, channel, declaration, refund_due_at)
           SELECT tenant_id, id, email, 'cs', 'web', 'orders-${run}', now() + interval '11 days'
           FROM orders WHERE id = '${returned}' RETURNING *)
         INSERT INTO return_lines (tenant_id, withdrawal_id, order_line_id, quantity, status)
         SELECT w.tenant_id, w.id, l.id, 1, 'requested' FROM w
         JOIN order_lines l ON l.order_id = w.order_id ORDER BY l.position OFFSET ${position} LIMIT 1
         RETURNING withdrawal_id`).split("\n")[0] ?? "";
  const first = declare(0);
  const back = (withdrawal: string) =>
    sql(`UPDATE withdrawals SET return_proof_at = now() WHERE id = '${withdrawal}'`);
  try {
    await page.goto(`/orders/${returned}`);
    const header = main().locator("header");
    await expect(header).toContainText("Return: waiting for the goods");
    await expect(header.getByRole("button")).toHaveText([/Receive goods/, /More actions/]);
    await expect(main()).toContainText("11 days left to refund");
    await expectAccessible(page, "an order with a return");
    back(first);
    back(declare(1));
    await moreAction(page, "Refresh");
    await expect(header).toContainText("Return: refund the customer");
    await header.getByRole("button", { name: /^Refund / }).click();
    const dialog = page.getByRole("dialog");
    const asked = await dialog.getByRole("heading").textContent();
    await page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));
    await page.waitForLoadState("networkidle");
    await expect(dialog.getByRole("heading")).toHaveText(asked ?? "");
    sql(`UPDATE withdrawals SET status = 'refunded', refunded_at = now() WHERE id = '${first}'`);
    await page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));
    await expect(dialog).toHaveCount(0);
    await expect(header.getByRole("button", { name: /^Refund / })).not.toHaveText(asked ?? "");
  } finally {
    sql(
      `DELETE FROM return_lines r USING withdrawals w WHERE w.id = r.withdrawal_id AND w.declaration = 'orders-${run}'`,
    );
    sql(`DELETE FROM withdrawals WHERE declaration = 'orders-${run}'`);
  }
});

const transfer = {
  id: "01a2a000-0000-7000-8000-000000000001",
  bank_account_id: "01a2a000-0000-7000-8000-000000000002",
  bank_tx_id: "T1",
  booked_on: "2026-12-20",
  amount_minor: 200_000,
  currency: "CZK",
  counterparty: "2000145399/0800",
  counterparty_name: "Tomáš Kučera",
  variable_symbol: "100205",
  source: "camt053",
  status: "overpaid",
  reason: "amount_over",
  order_id: "01a2a000-0000-7000-8000-000000000003",
  order_number: "100205",
  expected_minor: 151_200,
  note: "Eva: he will call back",
  created_at: "2026-12-20T10:00:00Z",
};

test("bank transfers show where they came from, can be found and lead to their decision", async () => {
  const asked: string[] = [];
  await page.route("**/admin/v1/bank-transactions?*", (route) => {
    asked.push(new URL(route.request().url()).searchParams.get("q") ?? "");
    const matched = { ...transfer, id: transfer.bank_account_id, status: "matched", reason: null };
    return route.fulfill({ json: { items: [transfer, matched], next_cursor: null } });
  });
  await page.route("**/admin/v1/payment-exceptions", (route) =>
    route.fulfill({ json: { bank_transactions: [transfer], orders: [] } }),
  );
  await page.goto("/payments/bank");
  await expect(rows()).toHaveCount(2);
  for (const row of [rows().first(), rows().last()]) {
    await expect(row).toContainText("2000145399/0800");
    await expect(row).toContainText("Variable symbol 100205");
  }
  await expect(rows().last().getByRole("link", { name: "Review" })).toHaveCount(0);
  await page.getByRole("searchbox").fill("kučera");
  await expect.poll(() => asked).toContain("kučera");
  await expectAccessible(page, "bank transactions");
  await page.getByRole("button", { name: "Import a statement" }).click();
  await expect(page.getByRole("dialog")).toContainText("The file ends in .xml.");
  await page.getByLabel("Format").selectOption("gpc");
  await expect(page.getByRole("dialog")).toContainText(".gpc or .abo");
  await expectAccessible(page, "import a statement");
  await page.keyboard.press("Escape");
  await rows().first().getByRole("link", { name: "Review" }).click();
  const row = main().getByRole("article");
  await expect(row).toBeInViewport();
  await expect(row).toContainText("2000145399/0800");
  await expect(row).toContainText("Eva: he will call back");
  await row.getByRole("button", { name: "Accept as paid" }).click();
  await expect(page.getByRole("dialog")).toContainText(
    "count as paid (1 512,00 Kč). The extra 488,00 Kč stays in your account",
  );
  await page.keyboard.press("Escape");
  await page.unrouteAll();
});

test("the archive translates known statuses, hides placeholders and wraps long numbers", async () => {
  await page.route("**/admin/v1/archived-orders?*", (route) =>
    route.fulfill({
      json: {
        items: [
          {
            id: transfer.id,
            number: "OLD-SHOP-EXPORT-2023-000000000000000000000000000417",
            placed_at: "2023-02-01T10:00:00Z",
            email: "erased@erased.invalid",
            currency: "CZK",
            total_minor: 12_345_600,
            status_label: "Vyřízeno",
            lines: [{ name: "Tričko", quantity: 4 }],
            created_at: "2026-12-20T10:00:00Z",
            updated_at: "2026-12-20T10:00:00Z",
          },
        ],
        next_cursor: null,
      },
    }),
  );
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/data/archived-orders");
  const row = rows().first();
  await expect(row).toContainText("Customer details removed");
  await expect(row).not.toContainText("erased.invalid");
  await expect(row).toContainText("Completed");
  expect(await tooWide()).toEqual([]);
  await expect(row.getByText("Original status: Vyřízeno")).toBeHidden();
  await row.getByText("Show items (4)").click();
  await expect(row.getByText("Original status: Vyřízeno")).toBeVisible();
  await expectAccessible(page, "archive on a phone");
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.unrouteAll();
});

test("on a phone what matters stands above the details", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`/orders?q=${placed.number}`);
  const mail = rows().first().getByText(email).first();
  await expect(mail).toBeVisible();
  expect((await mail.boundingBox())?.height).toBeLessThan(24);
  const line = {
    id: "l1",
    order_line_id: "l1",
    name: "Tričko Henley",
    options_label: "S",
    sku: "A",
  };
  await page.route("**/admin/v1/withdrawals?*", (route) =>
    route.fulfill({
      json: {
        items: [
          {
            ...{ id: "w1", order_id: id, order_number: placed.number, email, channel: "web" },
            ...{ status: "open", refund: "due", declaration: "x", late: false, overdue: false },
            amount: placed.total,
            declared_at: new Date().toISOString(),
            refund_due_at: new Date(Date.now() + 5 * 86_400_000).toISOString(),
            lines: [{ ...line, quantity: 1, status: "requested" }],
          },
        ],
      },
    }),
  );
  await page.goto("/withdrawals");
  const row = main().getByRole("article");
  const top = async (text: string | RegExp) =>
    (await row.getByText(text).first().boundingBox())?.y ?? Number.NaN;
  const goods = await top("Tričko Henley");
  expect(await top(placed.total.formatted)).toBeLessThan(goods);
  expect(await top("5 days left to refund")).toBeLessThan(goods);
  expect(await top("Receive goods")).toBeLessThan(goods);
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.unrouteAll();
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
    ["/orders?unpaid=true", "No unpaid orders to follow up", undefined],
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
