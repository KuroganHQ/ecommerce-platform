import { readFile } from "node:fs/promises";
import { expect, type Page, test } from "@playwright/test";
import type { components } from "../../packages/admin-client/src/schema";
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
  adminMoney,
  assistant,
  eventually,
  expectAccessible,
  moreAction,
  openPage,
  run,
  signInOwner,
  sql,
  tooWide,
} from "./support";

type AdminOrder = components["schemas"]["AdminOrder"];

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
const journey = () => main().getByRole("region", { name: "Where the order is" });
const story = () =>
  main()
    .getByRole("listitem")
    .filter({ has: page.locator("time") });
const tab = (name: string) => page.getByRole("tab", { name, exact: true });

test("the list names the customer, shows the goods and where the order is, and opens it", async () => {
  await page.goto(`/orders?q=${placed.number}`);
  await expect(main().getByRole("status").filter({ hasText: "1 order" })).toBeVisible();
  const row = rows().first();
  await expect(row).toContainText("Jana Nováková");
  await expect(row).toContainText(email);
  await expect(row).toContainText("2 items");
  await expect(row).toContainText("Step 2 of 4: Packed.");
  await expect(row).toContainText("Pack and ship it");
  await expect(row.locator("img:visible")).toHaveCount(1);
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
  await expect(header).toContainText("Jana Nováková");
  await expect(journey().getByRole("listitem")).toHaveText([
    "Paid, done",
    "Packed, waits for you",
    "Shipped, not yet",
    "Delivered, not yet",
  ]);
  await expect(journey()).toContainText("Pack the goods and create the label");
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
  await expect(journey()).toContainText("Being prepared");
  await journey().getByRole("button", { name: "Create label" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Create label" }).click();
  await expect(journey()).toContainText("Packed, hand it to the carrier");
  await expect(main().getByRole("heading", { name: "Shipments", exact: true })).toBeVisible();
  await expect(journey().getByRole("button")).toHaveText([/Download label/, /Mark as shipped/]);
  await expect(header.getByRole("button")).toHaveText([/More actions/]);
  await page.getByRole("button", { name: "More actions", exact: true }).click();
  await expect(page.getByRole("menuitem")).toHaveText([
    "Cancel label",
    "Refund",
    "Refresh",
    "Cancel order",
  ]);
  await expectAccessible(page, "order actions");
  await page.keyboard.press("Escape");
});

test("a parcel the carrier kept is named in words and the order is read again", async () => {
  const code = "parcel_left_at_carrier";
  const address = `**/admin/v1/orders/${id}/shipment`;
  let answered = false;
  await page.route(address, (route) => {
    if (route.request().method() !== "DELETE") return route.fallback();
    answered = true;
    return route.fulfill({
      status: 409,
      headers: { "access-control-allow-origin": new URL(page.url()).origin },
      json: {
        type: "about:blank",
        title: code,
        status: 409,
        code,
        detail: "server:",
        field: "7001",
      },
    });
  });
  await page.goto(`/orders/${id}`);
  const again = page.waitForRequest(
    (r) => answered && r.method() === "GET" && r.url().endsWith(`/orders/${id}`),
    { timeout: 5_000 },
  );
  await moreAction(page, "Cancel label");
  await again;
  await expect(main().getByRole("alert")).toContainText("Delete the parcel with the ID 7001");
  await expect(main()).not.toContainText("server:");
  await page.unroute(address);
});

test("a label InPost or DPD cannot cancel asks before it is cancelled", async () => {
  const [carrier, status, ref] = sql(
    `SELECT carrier, status, carrier_ref FROM shipments WHERE order_id = '${id}' LIMIT 1`,
  ).split("|");
  const set = (...to: (string | undefined)[]) =>
    sql(`UPDATE shipments SET carrier = '${to[0]}', status = '${to[1]}', carrier_ref = '${to[2]}',
           carrier_status = NULL WHERE order_id = '${id}'`);
  const dialog = page.getByRole("dialog");
  const asks = async (step: string, words: string) => {
    await moreAction(page, step);
    await expect(dialog).toContainText(words);
    await expectAccessible(page, words);
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
  };
  set("inpost_address", "label_created", "77");
  await page.goto(`/orders/${id}`);
  await asks("Cancel label", "you pay again for a new label");
  await asks("Cancel order", "InPost cannot cancel it");
  set("inpost_address", "creating", "77");
  await page.reload();
  await asks("Cancel label", "The InPost label with the ID 77 may already be paid");
  await moreAction(page, "Cancel label");
  await dialog.getByRole("button", { name: "Keep the label" }).click();
  await expect(dialog).toHaveCount(0);
  await asks("Cancel order", "The InPost label with the ID 77 may already be paid");
  set("inpost_address", "cancelled", "77");
  await page.reload();
  await expect(main()).toContainText("look at InPost for the parcel with the ID 77");
  await main().getByRole("button", { name: "Create label" }).click();
  const create = dialog.getByRole("button", { name: "Create label" });
  await expect(create).toBeDisabled();
  await dialog.getByRole("checkbox", { name: /parcel with the ID 77/ }).press("Space");
  await expect(create).toBeEnabled();
  await expectAccessible(page, "confirming a cancelled parcel");
  sql(`INSERT INTO shipments (tenant_id, order_id, carrier, status, carrier_ref, created_by)
       SELECT tenant_id, order_id, carrier, status, '78', 'test' FROM shipments WHERE order_id = '${id}'`);
  await create.click();
  await expect(dialog.getByRole("alert")).toContainText("parcel with the ID 78");
  await expect(dialog.getByRole("checkbox", { name: /parcel with the ID 78/ })).not.toBeChecked();
  await expect(create).toBeDisabled();
  await page.keyboard.press("Escape");
  sql(`DELETE FROM shipments WHERE order_id = '${id}' AND carrier_ref = '78'`);
  const number = "13810000000077";
  set("dpd_cz_address", "label_created", number);
  await page.reload();
  await asks("Cancel label", `Destroy the label with the number ${number}`);
  await asks("Cancel order", `Destroy the label with the number ${number}`);
  set("dpd_cz_address", "cancelled", number);
  await page.reload();
  await expect(main()).toContainText(`destroy the label with the number ${number}`);
  await main().getByRole("button", { name: "Create label" }).click();
  await expect(create).toBeDisabled();
  await dialog
    .getByRole("checkbox", { name: `I destroyed the label with the number ${number}` })
    .press("Space");
  await expect(create).toBeEnabled();
  await page.keyboard.press("Escape");
  const parcel = "NB0000000077F";
  set("balikovna_point", "label_created", parcel);
  await page.reload();
  await asks("Cancel label", `Cancel it in Podání Online (${parcel})`);
  set("balikovna_point", "cancelled", parcel);
  await page.reload();
  await expect(main()).toContainText(`find the parcel ${parcel} in Podání Online`);
  await main().getByRole("button", { name: "Create label" }).click();
  await expect(create).toBeDisabled();
  await dialog
    .getByRole("checkbox", { name: `The parcel ${parcel} is not in Podání` })
    .press("Space");
  await expect(create).toBeEnabled();
  await page.keyboard.press("Escape");
  set(carrier, status, ref);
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
  await expect(rows().first()).toContainText("Extra money came in, refund CZK 500.00");
  await page.goto(`/orders/${id}`);
  const alert = "The customer paid twice. CZK 500.00 is still to be refunded.";
  await expect(main().getByText(alert)).toBeVisible();
  await expect(main().getByRole("button", { name: "Refund CZK 500.00" })).toBeVisible();
  await openPage(page, "Orders", "Payment exceptions");
  const row = main().getByRole("article").filter({ hasText: placed.number });
  await expect(row).toContainText("Jana Nováková");
  await expect(row).toContainText("The customer paid twice. CZK 500.00 is still to be refunded.");
  await expect(row).not.toContainText("Kč");
  await expect(row.getByRole("button", { name: "Refund CZK 500.00" })).toBeVisible();
  await row.getByRole("button", { name: "Record a refund made elsewhere" }).click();
  await expect(page.getByRole("dialog")).toContainText("The shop moves no money");
  await page.keyboard.press("Escape");
  await expectAccessible(page, "payment problems");

  sql(`INSERT INTO refunds (tenant_id, order_id, attempt_id, amount_minor, currency, status, reason, created_by)
       SELECT tenant_id, order_id, id, amount_minor, currency, 'pending', 'duplicate_payment refund', 'test'
       FROM payment_attempts WHERE id = '${second}'`);
  await page.goto(`/orders?exception=true&q=${placed.number}`);
  await expect(rows().first()).toContainText("The refund of the extra money is on its way");
  await page.goto(`/orders/${id}`);
  await expect(
    main().getByText("The refund of CZK 500.00 is on its way, waiting for the payment provider."),
  ).toBeVisible();
  await expect(main()).toContainText("For the second payment");
  await expect(main()).not.toContainText(/was refunded|still to be refunded/);
  await expect(main().getByRole("button", { name: "Check the status" })).toBeVisible();
  await expect(main().getByRole("button", { name: "Try again" })).toHaveCount(0);
  await expect(main().getByRole("button", { name: /^Refund CZK|^Record|^Close/i })).toHaveCount(0);
  await page.goto("/payments/exceptions");
  await expect(row).toContainText("The refund of CZK 500.00 is on its way");
  await expect(row.getByRole("button")).toHaveCount(0);

  sql(`UPDATE refunds SET status = 'succeeded' WHERE attempt_id = '${second}'`);
  await page.goto(`/orders/${id}`);
  await expect(main().getByText("The extra CZK 500.00 was refunded.")).toBeVisible();
  await expect(main().getByRole("button", { name: "Close" })).toBeVisible();
  await page.goto("/payments/exceptions");
  await expect(row).toContainText("The extra CZK 500.00 was refunded.");
  await expect(row.getByRole("button")).toHaveText(["Close"]);
  await row.getByRole("button", { name: "Close" }).click();
  const close = page.getByRole("dialog");
  await expect(close.getByLabel("What was done")).toHaveValue(/CZK\s500\.00 was refunded/);
  await close.getByLabel("What was done").fill("Agreed with the customer");
  await close.getByRole("button", { name: "Close" }).click();
  await expect(row).toHaveCount(0);
  await page.goto(`/orders?q=${placed.number}`);
  await expect(rows().first()).not.toContainText("close the problem");
  await page.goto(`/orders/${id}`);
  await expect(main().getByRole("listitem").filter({ hasText: "settled" })).toContainText(
    "Agreed with the customer",
  );
});

const changedOrder = (change: (data: AdminOrder) => void) =>
  page.route(`**/admin/v1/orders/${id}`, async (route) => {
    const response = await route.fetch();
    const data: AdminOrder = await response.json();
    change(data);
    await route.fulfill({ response, json: data });
  });

test("a transfer of another amount is told as it came and sent back by hand", async () => {
  const total = placed.total.amount_minor;
  const shown = (amount_minor: number) => adminMoney({ amount_minor, currency: "CZK" });
  const attempt_id = sql(
    `SELECT id FROM payment_attempts WHERE order_id = '${id}' ORDER BY id LIMIT 1`,
  );
  const transfers = [
    { booked_on: "2026-12-18", amount_minor: 80_000 },
    { booked_on: "2026-12-20", amount_minor: total - 90_000 },
  ];
  const czk = (minor: number) => ({
    amount_minor: minor,
    currency: "CZK" as const,
    formatted: "",
  });
  await changedOrder((data) => {
    data.attempts = data.attempts.filter((a) => a.id === attempt_id);
    data.transfers = [{ attempt_id, amount_minor: total - 10_000, transfers }];
    data.events = data.events.map((e) =>
      e.kind === "payment_succeeded"
        ? { ...e, data: { attempt_id, method: "bank_transfer", amount_minor: total } }
        : e,
    );
  });
  await page.goto(`/orders/${id}`);
  const paid = story().filter({ hasText: "Paid: Bank transfer" });
  await expect(paid).toContainText("CZK 800.00 · Booked by the bank on Dec 18, 2026");
  await expect(paid).toContainText(`${shown(total - 90_000)} · Booked by the bank on Dec 20, 2026`);
  await expect(paid).toContainText("CZK 100.00 shortfall accepted");
  const payment = main()
    .locator("section")
    .filter({ has: page.getByRole("heading", { name: "Payment", exact: true }) });
  await expect(payment).toContainText(shown(total - 10_000));
  await expect(payment).toContainText("CZK 100.00 shortfall accepted");
  await page.unrouteAll();

  await changedOrder((data) => {
    data.order.status = "cancelled";
    data.order.exception = "late_payment";
    data.exception_money = {
      amount: czk(80_000),
      to_return: czk(80_000),
      on_its_way: czk(0),
      by_hand: true,
    };
  });
  await page.goto(`/orders/${id}`);
  await expect(main()).toContainText(
    "CZK 800.00 came in after the order was cancelled. Send it back from your bank, then record the refund here.",
  );
  await expect(main().getByRole("button", { name: /^Refund CZK/ })).toHaveCount(0);
  await expect(main().getByRole("button", { name: "Record the refund" })).toBeVisible();
  await expect(main().getByRole("link", { name: "See the transfer" })).toHaveAttribute(
    "href",
    `/payments/bank?q=${placed.number}`,
  );
  await page.unrouteAll();
});

test("checking a refund never asks for a payout, trying again does", async () => {
  let status = "pending";
  const asked: (string | null)[] = [];
  await changedOrder((data) => {
    data.refunds = [
      {
        ...{ id: "r1", amount: data.order.total, status, credit_note_id: "n1" },
        owed: status === "failed",
        ...{ created_by: "test", created_at: new Date().toISOString() },
      },
    ];
  });
  await page.route("**/admin/v1/refunds/r1/retry*", (route) => {
    asked.push(new URL(route.request().url()).searchParams.get("check"));
    status = asked.length === 1 ? "failed" : "succeeded";
    return route.fulfill({ json: { status } });
  });
  await page.goto(`/orders/${id}`);
  await main().getByRole("button", { name: "Check the status" }).click();
  await expect(page.getByText("The refund failed")).toBeVisible();
  await main().getByRole("button", { name: "Try again" }).click();
  await expect(main().getByRole("button", { name: "Try again" })).toHaveCount(0);
  expect(asked).toEqual(["true", "false"]);
  await page.unrouteAll();
});

test("the rest of a partly refunded return is one click away", async () => {
  let refunded = 1;
  await changedOrder((data) => {
    const [line] = data.order.lines;
    if (!line) throw new Error("the order has no line");
    const now = new Date().toISOString();
    data.withdrawals = [
      {
        ...{ id: "w1", order_id: id, order_number: placed.number, email, channel: "web" },
        ...{ status: "open", refund: "already_refunded", declaration: "x", late: false },
        ...{ owed: true, to_refund: true },
        ...{ refunded_elsewhere: refunded, refund_on_its_way: 0, refund_failed: 0, overdue: false },
        ...{
          declared_at: now,
          refund_due_at: now,
          goods_received_at: now,
          amount: line.unit_price,
        },
        rest: {
          lines: refunded === 2 ? [] : [{ order_line_id: line.id, quantity: 1 }],
          shipping: true,
        },
        lines: [
          {
            ...{ id: "l1", order_line_id: line.id, name: line.name, sku: line.sku },
            ...{ options_label: line.options_label, quantity: 2, status: "received" },
          },
        ],
      },
    ];
  });
  await page.goto(`/orders/${id}`);
  await main().getByRole("button", { name: "Refund the remaining piece" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("spinbutton")).toHaveValue("1");
  await expect(dialog.getByRole("spinbutton")).toHaveAttribute("max", "1");
  await expect(dialog.getByRole("button", { name: "Refund everything" })).toHaveCount(0);
  await expect(dialog.getByRole("checkbox", { name: /payment fee/i })).toHaveCount(0);
  await expect(dialog.getByRole("checkbox", { name: /shipping/i })).toBeChecked();
  await expect(dialog.getByRole("status")).toContainText("Tričko Henley × 1");
  await expectAccessible(page, "refund the rest of a return");
  await page.keyboard.press("Escape");

  refunded = 2;
  await page.reload();
  await expect(main()).toContainText(/Still to refund.*for shipping and fees\./);
  await main().getByRole("button", { name: "Refund shipping and fees" }).click();
  await expect(dialog.getByRole("spinbutton")).toHaveCount(0);
  await expect(dialog.getByRole("checkbox", { name: /shipping/i })).toBeChecked();
  await page.keyboard.press("Escape");
  await page.unrouteAll();
});

test("an unpaid order names the day it will be cancelled", async () => {
  await changedOrder((data) => {
    data.order.status = "pending";
    data.order.payment.status = "unpaid";
    data.order.payment.expires_at = "2026-12-24T09:30:00Z";
  });
  await page.goto(`/orders/${id}`);
  await expect(journey()).toContainText(
    /Waiting for the (customer to pay|bank transfer).*Will be cancelled if not paid by Dec 24, 2026/,
  );
  await page.unrouteAll();
});

test("an order that waits for its provider says so, and until when", async () => {
  await changedOrder((data) => {
    data.order.status = "pending";
    data.order.payment.status = "unpaid";
    data.order.payment.expires_at = "2026-12-24T09:30:00Z";
    data.order.payment.checking_until = "2026-12-25T09:30:00Z";
  });
  await page.goto(`/orders/${id}`);
  await expect(journey()).toContainText(/time to pay is over.*until Dec 25, 2026/);
  await expect(journey()).not.toContainText("Will be cancelled");
  await page.unrouteAll();
});

test("the reason of a cancellation stays with the order", async () => {
  await page.goto(`/orders/${id}`);
  await moreAction(page, "Cancel order");
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Reason").fill("Sold out");
  await expectAccessible(page, "cancel an order");
  await dialog.getByRole("button", { name: "Cancel order" }).click();
  await expect(journey()).toContainText("Cancelled");
  await expect(story().filter({ hasText: "Sold out" })).toHaveCount(1);
  await expect(main().getByRole("button", { name: "Create label" })).toHaveCount(0);
});

test("the filters and the selection say what they cover", async () => {
  await page.goto("/orders?to_ship=true");
  await expect(rows().first()).toBeVisible();
  const add = page.getByRole("button", { name: "Add filter" });
  await add.focus();
  await page.keyboard.press("Enter");
  const panel = page.getByRole("dialog", { name: "Filter orders" });
  await expect(panel.getByRole("tab", { name: "Order date" })).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(panel.getByRole("tab", { name: "Order status" })).toBeFocused();
  await panel.getByRole("checkbox", { name: "Processing" }).focus();
  await page.keyboard.press("Space");
  await expect(page).toHaveURL("/orders?to_ship=true&status=processing");
  await expect(panel.getByRole("checkbox", { name: "Processing" })).toBeFocused();
  await expectAccessible(page, "the filter panel");
  await page.keyboard.press("Escape");
  await expect(panel).toHaveCount(0);
  await expect(add).toBeFocused();
  await expect(rows().getByText("Pack and ship it")).toHaveCount(0);
  await add.click();
  await panel.getByRole("tab", { name: "Order status" }).click();
  await panel.getByRole("checkbox", { name: "Confirmed" }).focus();
  await page.keyboard.press("Space");
  await expect(page).toHaveURL("/orders?to_ship=true&status=confirmed&status=processing");
  await page.keyboard.press("Escape");
  const chip = page.getByRole("list", { name: "Filter orders" }).getByRole("listitem");
  await expect(chip.getByText("Confirmed +1", { exact: true })).toBeVisible();
  await expect(chip.getByText("Confirmed, Processing", { exact: true })).toBeAttached();
  await expect(
    rows().getByText("Pack and ship it").filter({ visible: true }).first(),
  ).toBeVisible();
  await page.getByRole("button", { name: "Remove filter: Order status" }).click();
  await expect(page).toHaveURL("/orders?to_ship=true");
  await expect(
    rows().getByText("Pack and ship it").filter({ visible: true }).first(),
  ).toBeVisible();
  await page.goto(`/orders?q=${placed.number}`);
  await page.getByRole("checkbox", { name: "Select the 1 shown" }).focus();
  await page.keyboard.press("Space");
  await expect(page.getByText("1 selected (at most 100)")).toBeVisible();
});

test("filters are saved as a tab of their own, renamed and deleted", async () => {
  const name = `Cash ${run}`;
  const save = page.getByRole("button", { name: "Save view" });
  await page.goto("/orders?to_ship=true");
  await expect(rows().first()).toBeVisible();
  await expect(save).toHaveCount(0);
  await page.goto("/orders?to_ship=true&status=confirmed&q=nobody");
  await save.click();
  const dialog = page.getByRole("dialog", { name: "Save view" });
  await expect(dialog).toContainText("the search text is not");
  await dialog.getByLabel("Name of the view").fill(name);
  await expectAccessible(page, "saving a view");
  await page.keyboard.press("Enter");
  await expect(tab(name)).toBeFocused();
  await expect(tab(name)).toHaveAttribute("aria-selected", "true");

  await tab("All").click();
  await expect(page).toHaveURL("/orders");
  await page.reload();
  await tab(name).click();
  await expect(page).toHaveURL(/\/orders\?view=[0-9a-f-]{36}&status=confirmed&to_ship=true$/);
  await expect(rows().first()).toBeVisible();

  const edit = async (item: string) => {
    await page.getByRole("button", { name: "Edit view" }).click();
    await page.getByRole("menuitem", { name: item }).click();
  };
  await edit("Rename view");
  await page.getByLabel("Name of the view").fill(`${name} now`);
  await page.getByRole("dialog").getByRole("button", { name: "Save" }).click();
  await expect(tab(`${name} now`)).toBeFocused();
  await edit("Delete view");
  await page.getByRole("dialog").getByRole("button", { name: "Delete view" }).click();
  await expect(tab(`${name} now`)).toHaveCount(0);
  await expect(tab("To ship")).toBeFocused();
  await expect(page).toHaveURL(/status=confirmed&to_ship=true$/);
});

test("the export leaves out a selected order that is no longer in the list", async () => {
  await page.goto("/orders");
  const select = rows().first().getByRole("checkbox");
  const name = (await select.getAttribute("aria-label")) ?? (await rows().first().innerText());
  const number = /\d{4,}/.exec(name)?.[0];
  await select.focus();
  await page.keyboard.press("Space");
  await expect(page.getByRole("button", { name: "Export 1 selected order" })).toBeVisible();
  const list = /\/admin\/v1\/orders\?/;
  const documents = "**/admin/v1/documents";
  await page.route(list, async (route) => {
    const response = await route.fetch();
    const body = (await response.json()) as { items: { number: string }[] };
    const items = body.items.filter((order) => String(order.number) !== number);
    await route.fulfill({ response, json: { ...body, items } });
  });
  await page.route(documents, (route) => route.fulfill({ status: 503, json: {} }));
  await page.getByRole("button", { name: "Print labels" }).click();
  await expect(rows().getByRole("link", { name: number, exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Export \d+ orders$/ })).toBeVisible();
  await page.unroute(list);
  await page.unroute(documents);
});

test("filters by day and total combine, fit a phone and come out as a spreadsheet", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`/orders?q=${placed.number}`);
  await page.getByRole("button", { name: "Add filter" }).click();
  const panel = page.getByRole("dialog", { name: "Filter orders" });
  await expect(panel).toBeInViewport({ ratio: 1 });
  await panel.getByLabel("From").fill("2020-01-31");
  await panel.getByLabel("To", { exact: true }).fill("2020-01-01");
  await panel.getByRole("button", { name: "Apply" }).click();
  await expect(panel.getByRole("alert")).toBeVisible();
  await panel.getByLabel("To", { exact: true }).fill("");
  await panel.getByRole("button", { name: "Apply" }).click();
  await expect(page).toHaveURL(`/orders?q=${placed.number}&placed_from=2020-01-31`);
  await panel.getByRole("tab", { name: "Total" }).click();
  await panel.getByLabel("Currency").selectOption("CZK");
  await panel.getByLabel("From").fill("1,50");
  await panel.getByLabel("From").press("Enter");
  await expect(page).toHaveURL(/&currency=CZK&total_min=150$/);
  expect(await tooWide(page)).toEqual([]);
  await expectAccessible(page, "the total filter on a phone");
  await panel.getByRole("button", { name: "Done" }).click();
  const chips = page.getByRole("list", { name: "Filter orders" }).getByRole("listitem");
  await expect(chips).toHaveText([/Order date: from Jan 31, 2020/, /Total: from CZK\s1.50/]);
  await expect(rows()).toHaveCount(1);

  const file = page.waitForEvent("download");
  await page.getByRole("button", { name: "Export 1 order" }).click();
  expect((await file).suggestedFilename()).toMatch(/^orders-\d{4}-\d{2}-\d{2}\.csv$/);
  const csv = await readFile(await (await file).path(), "utf8");
  expect(csv.startsWith("\uFEFFOrder number;Order date;Order status;")).toBe(true);
  expect(csv.trimEnd().split("\r\n")).toHaveLength(2);
  expect(csv).toContain(`\r\n${placed.number};`);
  await page.getByRole("checkbox", { name: `Select order ${placed.number}` }).focus();
  await page.keyboard.press("Space");
  await expect(page.getByRole("button", { name: "Export 1 selected order" })).toBeVisible();
  await page.setViewportSize({ width: 1280, height: 860 });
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
    await expect(journey()).toContainText("The customer is returning goods, waiting for them");
    await expect(journey().getByRole("button")).toHaveText([/Confirm goods received/]);
    await expect(main()).toContainText("11 days left to refund");
    await expectAccessible(page, "an order with a return");
    back(first);
    back(declare(1));
    await moreAction(page, "Refresh");
    await expect(journey()).toContainText("The customer sent goods back, refund them");
    await journey()
      .getByRole("button", { name: /^Refund / })
      .click();
    const dialog = page.getByRole("dialog");
    const asked = await dialog.getByRole("heading").textContent();
    await page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));
    await page.waitForLoadState("networkidle");
    await expect(dialog.getByRole("heading")).toHaveText(asked ?? "");
    sql(`UPDATE withdrawals SET status = 'refunded', refunded_at = now() WHERE id = '${first}'`);
    await page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));
    await expect(dialog).toHaveCount(0);
    await expect(journey().getByRole("button", { name: /^Refund / })).not.toHaveText(asked ?? "");
    sql(`UPDATE withdrawals SET status = 'refunded', refunded_at = now()
         WHERE declaration = 'orders-${run}'`);
    await moreAction(page, "Refresh");
    await expect(journey()).toContainText("The customer is returning goods, waiting for them");
    await expect(journey().getByRole("button")).toHaveText([/Confirm goods received/]);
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
  order_status: "pending",
  expected_minor: 151_200,
  received_minor: 0,
  order_currency: "CZK",
  to_return: false,
  note: "Eva: he will call back",
  created_at: "2026-12-20T10:00:00Z",
};

test("bank transfers show where they came from, can be found and lead to their decision", async () => {
  const asked: string[] = [];
  await page.route("**/admin/v1/bank-transactions?*", (route) => {
    asked.push(new URL(route.request().url()).searchParams.get("q") ?? "");
    const matched = {
      ...transfer,
      id: transfer.bank_account_id,
      status: "matched",
      reason: "manual",
      order_status: "confirmed",
    };
    const owed = { ...matched, id: transfer.order_id, order_status: "cancelled", to_return: true };
    return route.fulfill({
      json: { items: [transfer, owed, matched], next_cursor: null, total: 3 },
    });
  });
  const named: (string | null)[] = [];
  const second = { ...transfer, status: "partial", reason: "amount_short", note: null };
  await page.route("**/admin/v1/payment-exceptions*", (route) => {
    named.push(new URL(route.request().url()).searchParams.get("transaction"));
    const others = [
      { amount_minor: 71_200, received_minor: 80_000, order_status: "confirmed" },
      { amount_minor: 80_000, order_status: "cancelled" },
      { amount_minor: 141_200 },
      {
        ...{ amount_minor: 6_300, currency: "EUR", received_minor: 151_200 },
        ...{ status: "unmatched", reason: "currency_mismatch" },
      },
      { amount_minor: 200_000, status: "overpaid", order_status: "confirmed" },
      { amount_minor: 151_200, status: "unmatched", reason: "already_paid" },
    ].map((change, i) => ({ ...second, ...change, id: `t${i}`, counterparty_name: `Payer ${i}` }));
    const czk = (amount_minor: number) => ({ amount_minor, currency: "CZK", formatted: "" });
    const byHand = {
      ...{ id: transfer.order_id, number: "100203", email, placed_at: transfer.created_at },
      ...{ customer_name: "Lucie Dvořáková", exception: "late_payment" },
      exception_money: {
        ...{ amount: czk(80_000), to_return: czk(80_000), on_its_way: czk(0), by_hand: true },
      },
    };
    const settling = (name: string, on_its_way: number) => ({
      ...{ ...byHand, id: name, number: name, customer_name: name },
      exception_money: {
        ...{ amount: czk(80_000), to_return: czk(0), by_hand: false, on_its_way: czk(on_its_way) },
      },
    });
    const orders = [byHand, settling("Travels", 80_000), settling("Returned", 0)];
    return route.fulfill({ json: { bank_transactions: [transfer, ...others], orders } });
  });
  await page.goto("/payments/bank");
  await expect(rows()).toHaveCount(3);
  await expect(rows().nth(1)).toHaveText(/Refund neededMatched by hand to order 100205Solve itEva/);
  await expect(rows().nth(1).getByRole("link", { name: "Solve it" })).toHaveAttribute(
    "href",
    `/payments/exceptions#order-${transfer.order_id}`,
  );
  for (const row of [rows().first(), rows().last()]) {
    await expect(row).toContainText("2000145399/0800");
    await expect(row).toContainText("Variable symbol 100205");
  }
  await expect(rows().first()).toContainText("CZK 488.00 too much");
  await expect(rows().last()).toContainText("CZK 488.00 overpaid");
  await expect(rows().last().getByRole("link", { name: "Review" })).toHaveCount(0);
  await page.getByRole("searchbox").fill("kučera");
  await expect.poll(() => asked).toContain("kučera");
  await expectAccessible(page, "bank transactions");
  await page.getByRole("button", { name: "Import a statement" }).click();
  await expect(page.getByRole("dialog")).toContainText("The file ends in .xml.");
  const importFile = page.getByRole("dialog").getByRole("button", { name: "Import", exact: true });
  await expect(importFile).toBeDisabled();
  await page
    .getByLabel("Statement file")
    .setInputFiles({ name: "x.xml", mimeType: "text/xml", buffer: Buffer.from("<x/>") });
  await expect(importFile).toBeEnabled();
  await page.getByLabel("Format").selectOption("gpc");
  await expect(page.getByRole("dialog")).toContainText(".gpc or .abo");
  await expectAccessible(page, "import a statement");
  await page.keyboard.press("Escape");
  await rows().first().getByRole("link", { name: "Review" }).click();
  const from = (payer: string) => main().getByRole("article").filter({ hasText: payer });
  const row = from("Tomáš Kučera");
  await expect(row).toBeInViewport();
  expect(named).toContain(transfer.id);
  await expect(row).toContainText("2000145399/0800");
  await expect(row).toContainText("Eva: he will call back");
  await row.getByRole("button", { name: "Accept with CZK 488.00 overpaid" }).click();
  await expect(page.getByRole("dialog")).toContainText(
    "count as paid (CZK 1,512.00). The extra CZK 488.00 stays in your account",
  );
  await page.keyboard.press("Escape");
  await expect(from("Payer 0")).toContainText("CZK 800.00 in other transfers");
  await expect(from("Payer 0").getByRole("button", { name: "Accept as paid" })).toBeVisible();
  await expect(from("Payer 1")).toContainText(
    "CZK 800.00 came for order 100205, which is cancelled",
  );
  await expect(
    from("Payer 1").getByRole("button", { name: "Record CZK 800.00 for a refund" }),
  ).toBeVisible();
  await expect(
    from("Payer 2").getByRole("button", { name: "Accept, write off CZK 100.00" }),
  ).toBeVisible();

  await expect(from("Payer 3")).toContainText("€63.00");
  await expect(from("Payer 3")).toContainText("Expected CZK 1,512.00");
  await expect(from("Payer 3")).toContainText("CZK 1,512.00 in other transfers");
  await expect(
    from("Lucie Dvořáková").getByRole("link", { name: "See the transfer" }),
  ).toHaveAttribute("href", "/payments/bank?q=100203");

  const twice = from("Payer 4");
  await expect(twice).toContainText(
    "Order 100205 was already paid. This is a second payment: the whole CZK 2,000.00 is to be refunded",
  );
  await expect(twice).not.toContainText("Expected");
  await expect(from("Payer 5")).toContainText("the whole CZK 1,512.00 is to be refunded");
  await expect(from("Payer 5")).not.toContainText("Expected");
  const group = (name: string) => page.getByRole("region", { name });
  await expect(group("Needs you").getByRole("article")).toHaveCount(8);
  await expect(group("Waiting for the payment provider").getByRole("article")).toContainText(
    "Travels",
  );
  await expect(group("Ready to close").getByRole("article")).toContainText("Returned");
  await expect(group("Ready to close").getByRole("button", { name: "Close" })).toBeVisible();

  await row.getByRole("button", { name: "Actions" }).click();
  await page.getByRole("menuitem", { name: "Assign to order" }).click();
  const assign = page.getByRole("dialog");
  const confirm = assign.getByRole("button", { name: "Assign to order" });
  await assign.getByLabel("Order number").fill("9999999999");
  await expect(assign).toContainText("No order has the number 9999999999.");
  await expect(confirm).toBeDisabled();
  await assign.getByLabel("Order number").fill(`00${placed.number}`);
  await expect(assign).toContainText("Jana Nováková");
  await expect(assign).toContainText("The order is cancelled and the amount differs.");
  await expect(assign).toContainText(adminMoney(placed.total));
  await expect(confirm).toBeEnabled();
  await expectAccessible(page, "assign a transfer");
  await page.keyboard.press("Escape");
  await from("Payer 3").getByRole("button", { name: "Assign to order" }).click();
  await assign.getByLabel("Order number").fill(placed.number);
  await expect(assign).toContainText("in another currency and cannot take this transfer.");
  await expect(confirm).toBeDisabled();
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
          {
            id: transfer.order_id,
            number: "OLD-2",
            placed_at: "2023-02-01T10:00:00Z",
            email: "jana@example.test",
            currency: "CZK",
            total_minor: 100,
            status_label: "Stornováno",
            lines: [],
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
  await expect(row).toContainText("CZK 123,456.00");
  expect(await tooWide(page)).toEqual([]);
  const original = (label: string) =>
    main().getByText(`Original status: ${label}`).filter({ visible: true });
  await expect(original("Vyřízeno")).toHaveCount(1);
  await expect(original("Stornováno")).toHaveCount(1);
  await expect(rows().nth(1)).toContainText("No items in this archive entry");
  await row.getByText("Show items (4)").click();
  await expect(row.getByText("Tričko")).toBeVisible();
  await expectAccessible(page, "archive on a phone");
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.unrouteAll();
});

test("transfers are narrowed down by day, amount and source, and leave as a table", async () => {
  const asked: URLSearchParams[] = [];
  await page.route("**/admin/v1/bank-transactions?*", (route) => {
    const params = new URL(route.request().url()).searchParams;
    asked.push(params);
    const items = params.has("q") ? [] : [transfer];
    return route.fulfill({ json: { items, next_cursor: null, total: items.length } });
  });
  let sent: unknown;
  await page.route("**/admin/v1/bank-transactions/export", (route) => {
    sent = route.request().postDataJSON();
    return route.fulfill({
      body: "Date;Payer",
      contentType: "text/csv",
      headers: {
        "access-control-allow-origin": new URL(page.url()).origin,
        "access-control-expose-headers": "content-disposition",
        "content-disposition": 'attachment; filename="bank-transactions-2026-12-26.csv"',
      },
    });
  });
  await page.goto("/payments/bank?status=partial");
  await main().getByRole("button", { name: "Add filter" }).click();
  const panel = page.getByRole("dialog", { name: "Filter the list" });
  await panel.getByRole("tab", { name: "Booked on" }).click();
  await panel.getByLabel("From").fill("2026-12-01");
  await panel.getByRole("button", { name: "Apply" }).click();
  await panel.getByRole("tab", { name: "Amount" }).click();
  await panel.getByLabel("Currency").selectOption("CZK");
  await panel.getByLabel("From").fill("abc");
  await panel.getByRole("button", { name: "Apply" }).click();
  await expect(panel.getByRole("alert")).toBeVisible();
  await panel.getByLabel("From").fill("100");
  await panel.getByRole("button", { name: "Apply" }).click();
  await panel.getByRole("tab", { name: "Source" }).click();
  await panel.getByText("Uploaded statement").click();
  await panel.getByRole("button", { name: "Done" }).click();
  const filter = {
    status: ["partial"],
    source: ["statement"],
    booked_from: "2026-12-01",
    currency: "CZK",
    amount_min: 10_000,
  };
  await expect
    .poll(() => Object.fromEntries(asked.at(-1) ?? []))
    .toEqual({
      ...{ status: "partial", source: "statement", booked_from: "2026-12-01" },
      ...{ currency: "CZK", amount_min: "10000", limit: "50" },
    });
  await expectAccessible(page, "filtered bank transactions");
  const download = page.waitForEvent("download");
  await main().getByRole("button", { name: "Export 1 row" }).click();
  expect((await download).suggestedFilename()).toBe("bank-transactions-2026-12-26.csv");
  expect(sent).toEqual({ locale: "en", filter });

  await page.goto("/payments/bank");
  await page.getByRole("searchbox").fill("nobody");
  await expect(main().getByText("No transactions found")).toBeVisible();
  await main().getByRole("button", { name: "Clear filters" }).click();
  await expect(page).toHaveURL("/payments/bank");
  await expect(rows()).toHaveCount(1);
  await page.unrouteAll();
});

test("returns are narrowed down by whose turn it is", async () => {
  await page.goto("/withdrawals");
  const tab = (name: string) => page.getByRole("tab", { name, exact: true });
  await expect(tab("To settle")).toHaveAttribute("aria-selected", "true");
  await main().getByRole("button", { name: "Add filter" }).click();
  const panel = page.getByRole("dialog", { name: "Filter the list" });
  await panel.getByRole("tab", { name: "Status" }).click();
  await panel.getByText("Refunded", { exact: true }).click();
  await expect(page).toHaveURL(/state=refunded/);
  await panel.getByRole("button", { name: "Done" }).click();
  await expect(tab("All")).toHaveAttribute("aria-selected", "true");
  await tab("To settle").click();
  await expect(page).toHaveURL("/withdrawals");
});

test("an open return is named in the lists, with how late its refund is", async () => {
  const day = 86_400_000;
  await page.route("**/admin/v1/orders?*", async (route) => {
    const response = await route.fetch();
    const list: { items: Record<string, unknown>[] } = await response.json();
    const [late, open] = list.items;
    if (late) {
      late.open_return = true;
      late.return_due_at = new Date(Date.now() - 2 * day).toISOString();
      late.payment_status = "paid";
    }
    if (open) {
      open.open_return = true;
      open.return_awaited = true;
    }
    await route.fulfill({ response, json: list });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/orders");
  await expect(rows().first()).toContainText("Refund 2 days overdue");
  await expect(rows().nth(1)).toContainText("The customer is returning goods");
  await expect(rows().first()).toContainText(
    /(Bank transfer|Cash on delivery|Online payment \(Stripe\)|Test payment|GoPay), /,
  );
  expect(await tooWide(page)).toEqual([]);
  await expectAccessible(page, "orders with returns on a phone");
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.unrouteAll();
});

test("on a phone the delivery follows the items", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`/orders/${id}`);
  const top = async (name: string) =>
    (await main().getByRole("heading", { name, level: 2 }).first().boundingBox())?.y ?? Number.NaN;
  const delivery = await top("Delivery");
  expect(await top("Items")).toBeLessThan(delivery);
  expect(delivery).toBeLessThan(await top("Customer"));
  expect(delivery).toBeLessThan(await top("Timeline"));
  expect(await tooWide(page)).toEqual([]);
  await page.setViewportSize({ width: 1280, height: 860 });
});

test("on a phone what matters stands above the details", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  const long = `a-very-long-mailbox-name-of-one-customer-${run}@example.test`;
  await page.route("**/admin/v1/orders?*", async (route) => {
    const response = await route.fetch();
    const list: { items: { email: string }[] } = await response.json();
    for (const order of list.items) order.email = long;
    await route.fulfill({ response, json: list });
  });
  await page.goto(`/orders?q=${placed.number}`);
  const mail = rows().first().getByText(long).first();
  await expect(mail).toBeVisible();
  expect(await mail.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  expect(await tooWide(page)).toEqual([]);
  await page.unrouteAll();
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
            ...{ status: "open", refund: "due", declaration: "x", late: true, overdue: false },
            owed: true,
            amount: placed.total,
            refunded_elsewhere: 0,
            declared_at: new Date().toISOString(),
            refund_due_at: new Date(Date.now() + 5 * 86_400_000).toISOString(),
            lines: [{ ...line, quantity: 1, status: "requested" }],
          },
          {
            ...{
              id: "w3",
              order_id: id,
              order_number: "7",
              email: "b@example.test",
              channel: "web",
            },
            ...{ status: "open", refund: "already_refunded", declaration: "x", late: false },
            owed: true,
            ...{
              refunded_elsewhere: 1,
              refund_on_its_way: 1,
              refund_failed: 0,
              amount: placed.total,
              overdue: false,
              goods_received_at: new Date().toISOString(),
            },
            declared_at: new Date().toISOString(),
            refund_due_at: new Date(Date.now() + 5 * 86_400_000).toISOString(),
            lines: [{ ...line, quantity: 2, status: "received" }],
          },
          {
            ...{
              id: "w4",
              order_id: id,
              order_number: "7",
              email: "b@example.test",
              channel: "web",
            },
            ...{ status: "open", refund: "already_refunded", declaration: "x", late: false },
            owed: true,
            ...{
              refunded_elsewhere: 1,
              refund_on_its_way: 0,
              refund_failed: 1,
              failed_amount: { amount_minor: 45_000, currency: "CZK", formatted: "450,00 Kč" },
              amount: placed.total,
              overdue: false,
              goods_received_at: new Date().toISOString(),
            },
            declared_at: new Date().toISOString(),
            refund_due_at: new Date(Date.now() + 5 * 86_400_000).toISOString(),
            lines: [{ ...line, quantity: 2, status: "received" }],
          },
          {
            ...{
              id: "w2",
              order_id: id,
              order_number: "7",
              email: "b@example.test",
              channel: "web",
            },
            ...{ status: "open", refund: "already_refunded", declaration: "x", late: false },
            owed: true,
            ...{
              refunded_elsewhere: 1,
              refund_on_its_way: 0,
              refund_failed: 0,
              amount: placed.total,
              overdue: false,
              goods_received_at: new Date().toISOString(),
            },
            declared_at: new Date().toISOString(),
            refund_due_at: new Date(Date.now() + 5 * 86_400_000).toISOString(),
            lines: [{ ...line, quantity: 2, status: "received" }],
          },
        ],
      },
    }),
  );
  await page.goto("/withdrawals");
  const row = main().getByRole("article").first();
  const top = async (text: string | RegExp) =>
    (await row.getByText(text).first().boundingBox())?.y ?? Number.NaN;
  const goods = await top("Tričko Henley");
  expect(await top(adminMoney(placed.total))).toBeLessThan(goods);
  expect(await top("5 days left to refund")).toBeLessThan(goods);
  expect(await top("Confirm goods received")).toBeLessThan(goods);
  await expect(row).toContainText("Requested after the 14-day period");
  const partly = main().getByRole("article").last();
  await expect(partly).toContainText("The money for 1 of 2 pieces was already refunded.");
  await expect(partly).toContainText(`${adminMoney(placed.total)} 5 days left to refund`);
  await expect(main().getByRole("article").nth(1)).toContainText(
    "The refund for 1 of 2 pieces is on its way.",
  );
  await expect(main().getByRole("article").nth(1)).not.toContainText("already");
  const failed = main().getByRole("article").nth(2);
  await expect(failed).toContainText(/Failed refundCZK\s450\.00 for 1 of 2 pieces\./);
  await expect(failed).toContainText("Still to refund");
  await expect(
    failed.getByRole("link", { name: "Refund the rest from the order" }),
  ).toHaveAttribute("href", `/orders/${id}`);
  await expect(failed).not.toContainText(/already|on its way/);
  await expect(failed.getByRole("link", { name: "Try it again in the order" })).toHaveAttribute(
    "href",
    `/orders/${id}#refunds`,
  );
  await expect(
    partly.getByRole("link", { name: "Refund the rest from the order" }),
  ).toHaveAttribute("href", `/orders/${id}`);
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.unrouteAll();
});

test("empty pages say what will appear and offer the first step", async () => {
  const empty = { items: [], next_cursor: null, total: 0 };
  await page.route(
    /\/admin\/v1\/(orders|withdrawals|bank-transactions|archived-orders)\?/,
    (route) => route.fulfill({ json: empty }),
  );
  await page.route("**/admin/v1/payment-exceptions*", (route) =>
    route.fulfill({ json: { bank_transactions: [], orders: [], total: 0 } }),
  );
  for (const [url, title, step] of [
    ["/orders", "No orders yet", main().getByRole("link", { name: "Go to products" })],
    ["/orders?to_ship=true", "Nothing to ship", undefined],
    ["/orders?unpaid=true", "No unpaid orders to follow up", undefined],
    ["/orders?exception=true", "No problems", undefined],
    ["/withdrawals", "No withdrawals to settle", undefined],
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
    expect(await tooWide(page), url).toEqual([]);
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
    expect(await tooWide(page), url).toEqual([]);
  }
  await page.setViewportSize({ width: 1280, height: 860 });
});
