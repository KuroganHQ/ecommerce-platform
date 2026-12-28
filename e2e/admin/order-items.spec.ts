import { expect, type Locator, type Page, type Route, test } from "@playwright/test";
import { tabTo } from "../keyboard";
import { expectAccessible } from "./support";

type Change = {
  lines?: { order_line_id: string; quantity: number }[];
  add?: { variant_id: string; quantity: number }[];
};
type Item = {
  id: string;
  sku: string;
  name: string;
  quantity: number;
  unit: number;
  variant?: string;
  refunded?: number;
};
type Answer = { status: number; json: unknown };
type Waiting = {
  id: string;
  expires_at: string;
  difference: unknown;
  new_total: unknown;
  added: unknown[];
  removed: unknown[];
};

const money = (amount_minor: number) => ({
  amount_minor,
  currency: "CZK",
  formatted: `${amount_minor / 100} Kč`,
});
const kc = (crowns: number) => new RegExp(`${crowns}(\\.00)?\\b`);
const problem = (status: number, code: string, more = {}): Answer => ({
  status,
  json: { type: "about:blank", title: code, status, code, detail: `server: ${code}`, ...more },
});
const CAP = { variant_id: "v-cap", sku: "CAP-1", name: "Cap", unit: 15_000 };
const SCARF = { variant_id: "v-scarf", sku: "SCARF-1", name: "Scarf", unit: 9_000 };

function newOrder(id: string, number: string) {
  return {
    id,
    number,
    version: 1,
    method: "stripe",
    carrier: "ppl",
    paid: true,
    items: [
      { id: `${id}-shirt`, sku: "SHIRT-1", name: "Shirt", quantity: 2, unit: 10_000 },
      { id: `${id}-hoodie`, sku: "HOODIE-1", name: "Hoodie", quantity: 1, unit: 50_000 },
    ] as Item[],
    locked: undefined as string | undefined,
    events: [] as unknown[],
    waiting: undefined as Waiting | undefined,
    checking_until: null as string | null,
    dropped: [] as string[],
    more: {} as Record<string, unknown>,
    exception: undefined as string | undefined,
  };
}
type Order = ReturnType<typeof newOrder>;

function newOrderPreview(order: { lines: { variant_id: string; quantity: number }[] }) {
  const total = money(order.lines.reduce((sum, l) => sum + l.quantity * CAP.unit, 0));
  return {
    short: [],
    checkout: {
      cart: { lines: [] },
      missing: [],
      ship_to_countries: ["CZ"],
      shipping_methods: [],
      payment_methods: [],
      vat_decision: { treatment: "standard", reason: "private_buyer" },
      totals: { total, shipping: money(0), payment_fee: money(0), vat: [] },
    },
  };
}

function held() {
  let release = () => {};
  const until = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { until, release };
}

async function open(page: Page, { role = "owner", lang = "en", at = "/orders/o1" } = {}) {
  const orders = [newOrder("o1", "1001"), newOrder("o2", "1002")];
  const state = {
    orders,
    order: orders[0] as Order,
    prices: { [CAP.variant_id]: CAP.unit, [SCARF.variant_id]: SCARF.unit } as Record<
      string,
      number
    >,
    soldOut: new Set<string>(),
    previews: [] as Change[],
    posts: [] as { key?: string; shop?: string; body: Record<string, unknown> }[],
    drops: [] as { edit: string; shop?: string }[],
    retries: [] as string[],
    reads: 0,
    made: new Map<string, unknown>(),
    refuse: undefined as Answer | undefined,
    refuseAction: undefined as Answer | undefined,
    details: undefined as Promise<void> | undefined,
    probe: undefined as (() => Promise<Answer>) | undefined,
    lose: false,
    broken: false,
    check: undefined as (() => Promise<void>) | undefined,
    before: undefined as ((route: Route) => Promise<boolean>) | undefined,
  };
  const total = (items: Item[]) => items.reduce((sum, i) => sum + i.quantity * i.unit, 0);
  const shown = (i: Item, quantity: number) => ({
    sku: i.sku,
    name: i.name,
    options_label: "",
    quantity,
    total: money(quantity * i.unit),
  });
  const price = (order: Order, change: Change): Answer & { items?: Item[] } => {
    if (order.locked) return problem(409, order.locked);
    if (order.waiting) return problem(409, "change_waiting");
    const removed: unknown[] = [];
    const add = [...(change.add ?? [])];
    const items = order.items.flatMap((item) => {
      const to = change.lines?.find((l) => l.order_line_id === item.id)?.quantity ?? item.quantity;
      if (to < item.quantity) removed.push(shown(item, item.quantity - to));
      if (to > item.quantity)
        add.push({ variant_id: item.variant ?? item.id, quantity: to - item.quantity });
      return to ? [{ ...item, quantity: Math.min(to, item.quantity) }] : [];
    });
    if (change.lines?.some((l) => !order.items.some((i) => i.id === l.order_line_id)))
      return problem(409, "order_changed");
    if (items.some((i) => i.quantity < (i.refunded ?? 0))) return problem(409, "already_refunded");
    if (!add.length && !removed.length) return problem(422, "nothing_to_change");
    if (add.some((l) => state.soldOut.has(l.variant_id))) return problem(409, "insufficient_stock");
    const caps = add.filter((l) => l.variant_id === CAP.variant_id);
    if (caps.reduce((sum, l) => sum + l.quantity, 0) > 5) return problem(409, "insufficient_stock");
    const added = add.map((l, n) => {
      const known = [CAP, SCARF].find((c) => c.variant_id === l.variant_id);
      const same = order.items.find((i) => i.id === l.variant_id);
      return {
        id: `${order.id}-new-${order.version}-${n}`,
        sku: known?.sku ?? same?.sku ?? "",
        name: known?.name ?? same?.name ?? "",
        quantity: l.quantity,
        unit: state.prices[l.variant_id] ?? same?.unit ?? 0,
      };
    });
    const next = [...items, ...added];
    if (!next.length) return problem(409, "last_item");
    const [before, after] = [total(order.items), total(next)];
    const back = order.paid ? Math.max(before - after, 0) : 0;
    const due = order.paid && after > before ? after - before : 0;
    const credit = -(removed as { total: { amount_minor: number } }[]).reduce(
      (sum, r) => sum + r.total.amount_minor,
      0,
    );
    const documents = order.paid
      ? [
          ...(credit ? [{ kind: "credit_note", total: money(credit), corrects: "F-77" }] : []),
          ...(added.length
            ? [{ kind: "invoice", total: money(total(added)), corrects: null }]
            : []),
        ]
      : [];
    return {
      status: 200,
      items: next,
      json: {
        added: added.map((i) => shown(i, i.quantity)),
        removed,
        vat: [],
        old_total: money(before),
        new_total: money(after),
        difference: money(after - before),
        refund: back ? money(back) : null,
        due: due ? money(due) : null,
        days_to_pay: due ? 7 : null,
        needs_iban: back > 0 && order.method === "bank_transfer",
        documents,
        confirmation: JSON.stringify([order.version, next, before, after]),
      },
    };
  };
  const wait = (order: Order, { difference, new_total, added, removed }: Waiting) => {
    const id = `${order.id}-change-${order.version}`;
    const expires_at = "2026-12-31T17:30:00Z";
    order.waiting = { id, expires_at, difference, new_total, added, removed };
  };
  const view = (o: Order) => ({
    actions: {
      create_label: !o.locked && !o.waiting,
      cancel_label: o.locked === "label_exists",
      cancel: o.locked !== "order_cancelled",
    },
    attempts: [],
    customer_id: null,
    events: o.events,
    invoices: [],
    line_products: [],
    market_id: "m1",
    refunds: [],
    ship_to_country: "CZ",
    shipments: [],
    transfers: [],
    withdrawals: [],
    ...o.more,
    order: {
      id: o.id,
      number: o.number,
      email: "jana@example.test",
      phone: "+420777123456",
      billing_address: {
        name: "Jana Nováková",
        street: "Dlouhá 12",
        city: "Praha",
        postal_code: "110 00",
        country: "CZ",
      },
      currency: "CZK",
      locale: "cs",
      status: o.paid ? "confirmed" : "pending",
      fulfillment_status: "unfulfilled",
      exception: o.exception,
      placed_at: "2026-12-20T10:00:00Z",
      charges: [],
      vat: [],
      lines: o.items.map((i) => ({
        ...shown(i, i.quantity),
        id: i.id,
        variant_id: i.variant ?? i.id,
        unit_price: money(i.unit),
        discount: money(0),
        tax: money(0),
        tax_rate: "21",
      })),
      payment: {
        method: o.method,
        status: o.paid ? "paid" : "unpaid",
        can_pay: false,
        can_retry: false,
        pays_by_link: false,
        change: o.waiting ?? null,
        checking_until: o.checking_until,
      },
      shipping: { carrier: o.carrier, name: "PPL" },
      ...Object.fromEntries(
        ["discount", "payment_fee", "rounding", "shipping_total", "vat_total"].map((k) => [
          k,
          money(0),
        ]),
      ),
      subtotal: money(total(o.items)),
      total: money(total(o.items)),
    },
  });
  const part = (value: unknown) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const claims = { sub: "u1", email: "me@example.test", iat: now, auth_time: now, exp: now + 3000 };
  await page.addInitScript((l) => localStorage.setItem("admin.locale", l), lang);
  await page.route("**/api/auth/**", (route) =>
    route.fulfill({
      json: route.request().url().endsWith("/token")
        ? { token: `${part({ alg: "none" })}.${part(claims)}.x` }
        : null,
    }),
  );
  await page.route("**/admin/v1/**", async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname.replace(/^.*\/admin\/v1/, "");
    const headers = {
      "access-control-allow-origin": new URL(page.url()).origin,
      "access-control-allow-headers":
        "authorization, content-type, x-tenant-id, idempotency-key, x-e2e-rate-key",
      "access-control-allow-methods": "*",
    };
    const send = ({ status, json }: Answer) => route.fulfill({ status, headers, json });
    const ok = (json: unknown) => send({ status: 200, json });
    if (request.method() === "OPTIONS") return route.fulfill({ status: 204, headers });
    if (path === "/me")
      return ok({
        user_id: "u1",
        email: "me@example.test",
        is_superadmin: false,
        memberships: ["a", "b"].map((s) => ({
          tenant_id: s,
          slug: s,
          name: `Shop ${s.toUpperCase()}`,
          role,
        })),
      });
    if (path === "/inventory")
      return ok({
        next_cursor: null,
        items: [CAP, SCARF].map((c) => ({
          variant_id: c.variant_id,
          sku: c.sku,
          name: { en: c.name, cs: c.name, sk: c.name },
          variant: [],
          track: true,
          allow_backorder: false,
          available: 5,
        })),
      });
    const [, retried] = /^\/refunds\/([^/]+)\/retry$/.exec(path) ?? [];
    if (retried) {
      state.retries.push(retried);
      return ok({ id: retried, status: "succeeded" });
    }
    const [, id, action] = /^\/orders\/([^/]+)(?:\/(.+))?$/.exec(path) ?? [];
    const order = orders.find((o) => o.id === id);
    if (path === "/markets")
      return ok({
        items: [
          {
            id: "m1",
            name: "Czechia",
            currency: "CZK",
            country_codes: ["CZ"],
            default_locale: "cs",
            is_default: true,
          },
        ],
      });
    if (path === "/orders/preview") {
      await state.check?.();
      return ok(newOrderPreview(request.postDataJSON()));
    }
    if (path === "/orders" && request.method() === "POST") {
      state.posts.push({
        key: request.headers()["idempotency-key"],
        body: request.postDataJSON() as Record<string, unknown>,
      });
      if (await state.before?.(route)) return;
      if (state.refuse) return send(state.refuse);
      return ok({ order_id: "o1" });
    }
    if (path === "/orders")
      return ok({
        next_cursor: null,
        items: orders.map((o) => {
          const { order } = view(o);
          return {
            ...order,
            payment_status: order.payment.status,
            payment_method: order.payment.method,
            carrier: order.shipping.carrier,
            customer_name: "Jana Nováková",
            item_count: o.items.length,
            line_count: o.items.length,
            pictures: o.items.map(() => null),
          };
        }),
      });
    if (!order) return ok({ items: [], next_cursor: null });
    if (!action) {
      await state.details;
      if (state.broken) return send(problem(500, "internal"));
      state.reads += 1;
      return ok(view(order));
    }
    if (action === "edits/preview") {
      const change = request.postDataJSON() as Change;
      const probe = !change.lines?.length && !change.add?.length;
      if (probe && state.probe) return send(await state.probe());
      if (!probe) state.previews.push(change);
      if (!probe && (await state.before?.(route))) return;
      return send(price(order, change));
    }
    const [, edit] = /^edits\/(.+)$/.exec(action) ?? [];
    if (edit && request.method() === "DELETE") {
      state.drops.push({ edit, shop: request.headers()["x-tenant-id"] });
      if (state.refuse) return send(state.refuse);
      if (order.waiting?.id === edit) {
        order.waiting = undefined;
        order.dropped.push(edit);
      } else if (!order.dropped.includes(edit)) return send(problem(409, "change_ended"));
      if (await state.before?.(route)) return;
      return route.fulfill({ status: 204, headers });
    }
    if (state.refuseAction && !action.startsWith("edits")) return send(state.refuseAction);
    if (action === "shipment")
      order.locked = request.method() === "POST" ? "label_exists" : undefined;
    if (action === "cancel") order.locked = "order_cancelled";
    if (action !== "edits") return ok({ items: [] });
    const body = request.postDataJSON() as Record<string, unknown>;
    const key = request.headers()["idempotency-key"];
    state.posts.push({ key, shop: request.headers()["x-tenant-id"], body });
    if (state.lose) {
      state.lose = false;
      return route.abort();
    }
    const answer = (): Answer => {
      if (key && state.made.has(key)) return { status: 200, json: state.made.get(key) };
      if (state.refuse) return state.refuse;
      const priced = price(order, body.changes as Change);
      if (!priced.items) return priced;
      const preview = priced.json as { confirmation: string };
      if (preview.confirmation !== body.confirmation)
        return problem(409, "order_changed", { preview });
      if ((priced.json as { due: unknown }).due) wait(order, priced.json as Waiting);
      else order.items = priced.items;
      order.version += 1;
      if (key) state.made.set(key, preview);
      return priced;
    };
    const result = answer();
    if (await state.before?.(route)) return;
    return send(result);
  });
  await page.goto(at);
  return state;
}

const dialog = (page: Page) => page.getByRole("dialog", { name: "Change items" });
const quantity = (page: Page, name: string) =>
  dialog(page).getByLabel(`Quantity: ${name}`, { exact: true });
const confirm = (page: Page) => dialog(page).getByRole("button", { name: "Confirm change" });
const result = (page: Page) => dialog(page).getByRole("region", { name: "After the change" });

const goesBack = (page: Page) =>
  result(page).locator("dt", { hasText: "Goes back" }).locator("xpath=following-sibling::dd[1]");

const opener = (page: Page) => page.getByRole("button", { name: "Change items" });

async function change(page: Page) {
  await page.getByRole("button", { name: "Change items" }).click();
  await expect(dialog(page)).toBeVisible();
}

async function add(page: Page, name: string) {
  await dialog(page).getByRole("searchbox").fill(name);
  await dialog(page)
    .getByRole("button", { name: new RegExp(`^${name}`) })
    .click();
}

test("a lower quantity shows the totals, the refund and the documents, and is made once", async ({
  page,
}) => {
  const server = await open(page);
  await change(page);
  await quantity(page, "Shirt").fill("1");
  await expect(result(page)).toContainText(kc(700));
  await expect(result(page)).toContainText(kc(600));
  await expect(result(page)).toContainText("Goes back the way it was paid");
  await expect(goesBack(page)).toHaveText(kc(100));
  await quantity(page, "Shirt").fill("0");
  await expect(goesBack(page)).toHaveText(kc(200));
  await quantity(page, "Shirt").fill("1");
  await expect(goesBack(page)).toHaveText(kc(100));
  await expect(result(page)).toContainText("Credit note for invoice F-77");
  await expectAccessible(page, "change items");
  await confirm(page).dblclick();
  await expect(dialog(page)).toHaveCount(0);
  await expect(page.getByText("Items changed", { exact: true })).toBeVisible();
  expect(server.posts).toHaveLength(1);
  expect(server.posts[0]?.body.changes).toEqual({
    lines: [{ order_line_id: "o1-shirt", quantity: 1 }],
    add: [],
  });
  await expect(page.getByRole("main")).toContainText(kc(600));
});

const follow = (page: Page, href: string) =>
  page.evaluate((to) => {
    const link = document.createElement("a");
    link.href = to;
    document.querySelector("main")?.append(link);
    link.click();
    link.remove();
  }, href);

const alert = (page: Page) => result(page).getByRole("alert");

test("an item is swapped: removed, put back, removed again, another one added", async ({
  page,
}) => {
  const server = await open(page);
  await change(page);
  await dialog(page).getByRole("button", { name: "Remove Hoodie" }).click();
  await expect(quantity(page, "Hoodie")).toHaveValue("0");
  await expect(dialog(page).getByRole("button", { name: "Put back Hoodie" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(quantity(page, "Hoodie")).toHaveValue("1");
  await expect(result(page)).toContainText("Change a quantity or add an item");
  await page.keyboard.press("Enter");
  await add(page, "Cap");
  await quantity(page, "Cap").fill("2");
  await expect(result(page)).toContainText("+ 2 × Cap");
  await expect(result(page)).toContainText("− 1 × Hoodie");
  await expect(result(page)).toContainText("Invoice for the added items");
  await expect(result(page)).toContainText(kc(500));
  await confirm(page).click();
  await expect(dialog(page)).toHaveCount(0);
  expect(server.order.items.map((i) => [i.name, i.quantity])).toEqual([
    ["Shirt", 2],
    ["Cap", 2],
  ]);
});

test("the last item cannot be removed: staff are pointed to cancelling", async ({ page }) => {
  const server = await open(page);
  await change(page);
  for (const name of ["Shirt", "Hoodie"])
    await dialog(page)
      .getByRole("button", { name: `Remove ${name}` })
      .click();
  await expect(alert(page)).toContainText("choose Cancel order under More actions");
  await confirm(page).click({ force: true });
  expect(server.posts).toHaveLength(0);
  await expect(quantity(page, "Shirt")).toHaveValue("0");
});

test("an unpaid order may get more expensive and issues no document", async ({ page }) => {
  const server = await open(page);
  server.order.paid = false;
  await page.reload();
  await change(page);
  await add(page, "Cap");
  await expect(result(page)).toContainText(kc(850));
  await expect(result(page).locator("dt", { hasText: "Documents issued" })).toBeVisible();
  await expect(result(page).locator("dd", { hasText: "nothing" })).toHaveCount(2);
  await confirm(page).click();
  await expect(dialog(page)).toHaveCount(0);
  expect(server.order.items).toHaveLength(3);
});

const banner = (page: Page) => page.getByRole("region", { name: "waits for the payment" });

test("a paid order that gets more expensive waits for the customer's money", async ({ page }) => {
  const server = await open(page);
  await change(page);
  await add(page, "Cap");
  const due = result(page)
    .locator("dt", { hasText: "Customer has to pay" })
    .locator("xpath=following-sibling::dd[1]");
  await expect(due).toHaveText(kc(150));
  await expect(result(page)).toContainText(
    "The customer gets a payment request by email and has 7 days to pay.",
  );
  await expect(result(page)).not.toContainText("Goes back");
  await expectAccessible(page, "a change that has to be paid");
  await confirm(page).click();
  await expect(dialog(page)).toHaveCount(0);
  await expect(page.getByText("The change is confirmed", { exact: true })).toBeVisible();
  await expect(banner(page)).toContainText("+ 1 × Cap");
  await expect(banner(page)).toContainText(kc(150));
  expect(server.posts).toHaveLength(1);
  await expect(page.getByRole("main")).toContainText(kc(700));
});

for (const [what, item, to, waiting] of [
  ["a change that waits", "Hoodie", "2", true],
  ["a change that needs no money", "Shirt", "1", false],
] as const)
  test(`after confirming ${what} by keyboard the focus is not lost`, async ({ page }) => {
    await open(page);
    await opener(page).press("Enter");
    await quantity(page, item).press("ControlOrMeta+a");
    await quantity(page, item).pressSequentially(to);
    await expect(confirm(page)).toHaveAttribute("aria-disabled", "false");
    await confirm(page).press("Enter");
    await expect(dialog(page)).toHaveCount(0);
    await expect(banner(page)).toHaveCount(waiting ? 1 : 0);
    await expect(opener(page)).toHaveCount(waiting ? 0 : 1);
    await expect(waiting ? page.getByRole("main") : opener(page)).toBeFocused();
  });

const dropButton = (page: Page) => banner(page).getByRole("button", { name: "Drop change" });
const question = (page: Page) => page.getByRole("dialog", { name: "Drop change" });
const answer = (page: Page) => question(page).getByRole("button", { name: "Drop change" });
const waits = (more: Partial<Waiting> = {}): Waiting => ({
  id: "change-1",
  expires_at: "2026-12-31T17:30:00Z",
  difference: money(5_000),
  new_total: money(75_000),
  added: [{ sku: "CAP-1", name: "Cap", options_label: "Blue", quantity: 1, total: money(15_000) }],
  removed: [
    { sku: "SHIRT-1", name: "Shirt", options_label: "", quantity: 1, total: money(10_000) },
  ],
  ...more,
});

async function openWaiting(page: Page, how: Parameters<typeof open>[1] = {}) {
  const server = await open(page, { ...how, at: "/orders" });
  server.order.waiting = waits();
  await follow(page, "/orders/o1");
  await expect(page.getByRole("heading", { name: /1001/, level: 1 })).toBeVisible();
  return server;
}

test("a waiting change asks for no payment while the provider is asked about it", async ({
  page,
}) => {
  const server = await open(page, { at: "/orders" });
  server.order.waiting = waits();
  server.order.checking_until = "2027-01-01T17:30:00Z";
  await follow(page, "/orders/o1");
  await expect(banner(page)).toContainText("+ 1 × Cap, Blue");
  await expect(banner(page)).not.toContainText("The customer has to pay");
  const journey = page.getByRole("region", { name: "Where the order is" });
  await expect(journey).toContainText(/time to pay is over.*until Jan 1, 2027/);
});

test("a waiting change says what it is, until when, and what it holds up; dropping asks once", async ({
  page,
}) => {
  const server = await openWaiting(page);
  await expect(banner(page)).toContainText("− 1 × Shirt");
  await expect(banner(page)).toContainText("+ 1 × Cap, Blue");
  await expect(banner(page)).toContainText(kc(50));
  await expect(banner(page)).toContainText(/Dec 31, 2026, \d+:30/);
  await expect(banner(page)).toContainText("The order stays as it was until the money is there.");
  await expect(banner(page)).toContainText("no parcel label, no other change and no refund");
  await expect(page.getByRole("main")).toContainText(
    "Items cannot be changed. A change of the items",
  );
  await expectAccessible(page, "a waiting change", {
    within: 'section[aria-label="A change of the items waits for the payment"]',
  });
  await dropButton(page).click();
  await expect(question(page)).toContainText("The order stays as it was.");
  await expectAccessible(page, "drop a change");
  await question(page).getByRole("button", { name: "Keep waiting" }).click();
  await expect(question(page)).toHaveCount(0);
  expect(server.drops).toHaveLength(0);
  await dropButton(page).click();
  await answer(page).dblclick();
  await expect(banner(page)).toHaveCount(0);
  await expect(page.getByText("Change dropped", { exact: true })).toBeVisible();
  expect(server.drops).toEqual([{ edit: "change-1", shop: "a" }]);
  await expect(opener(page)).toBeVisible();
});

test("a drop while the customer is just paying says so, and the change still waits", async ({
  page,
}) => {
  const server = await openWaiting(page);
  server.refuse = problem(409, "payment_in_progress");
  await dropButton(page).click();
  await answer(page).click();
  await expect(question(page).getByRole("alert")).toHaveText(
    "The customer is just paying. Try again in a few minutes.",
  );
  await expect(answer(page)).toBeFocused();
  server.refuse = undefined;
  await answer(page).click();
  await expect(question(page)).toHaveCount(0);
  await expect(banner(page)).toHaveCount(0);
});

test("a change that was paid meanwhile is not dropped, and staff read that it no longer waits", async ({
  page,
}) => {
  const server = await openWaiting(page);
  await dropButton(page).click();
  server.order.waiting = undefined;
  await answer(page).click();
  await expect(page.getByRole("main").getByRole("status")).toContainText(
    "The change no longer waits.",
  );
  await expect(question(page)).toHaveCount(0);
  await expect(banner(page)).toHaveCount(0);
  expect(await page.getByText("Change dropped", { exact: true }).count()).toBe(0);
});

for (const [what, arrived] of [
  ["reached the shop", true],
  ["never reached it", false],
] as const)
  test(`a lost answer to a drop that ${what} shows what is true now`, async ({ page }) => {
    const server = await openWaiting(page);
    await dropButton(page).click();
    server.before = async (route) => {
      server.before = undefined;
      if (!arrived) server.order.waiting = waits();
      await route.abort();
      return true;
    };
    await answer(page).click();
    if (arrived) {
      await expect(page.getByRole("main").getByRole("status")).toContainText("no longer waits");
      await expect(banner(page)).toHaveCount(0);
      return;
    }
    await expect(question(page).getByRole("alert")).toContainText("The change still waits.");
    await answer(page).click();
    await expect(question(page)).toHaveCount(0);
    await expect(banner(page)).toHaveCount(0);
    expect(server.drops).toHaveLength(2);
  });

test("a change that somebody else dropped or the customer paid leaves the open page by itself", async ({
  page,
}) => {
  await page.clock.install();
  const server = await openWaiting(page);
  await expect(banner(page)).toBeVisible();
  await expect(opener(page)).toHaveCount(0);
  server.order.waiting = undefined;
  await page.clock.runFor(20_000);
  await expect(banner(page)).toHaveCount(0);
  await expect(opener(page)).toBeVisible();
});

test("a late answer to a drop does not reach another order in another shop", async ({ page }) => {
  const server = await openWaiting(page);
  const second = server.orders[1];
  if (second) second.waiting = waits({ id: "change-2", difference: money(7_700) });
  const slow = held();
  server.before = async () => {
    server.before = undefined;
    await slow.until;
    return false;
  };
  await dropButton(page).click();
  await answer(page).click();
  await expect.poll(() => server.drops.length).toBe(1);
  await follow(page, "/orders");
  await page.getByRole("button", { name: /^Shop: / }).click();
  await page.getByRole("menuitem", { name: "Shop B" }).click();
  await expect(page.getByRole("button", { name: "Shop: Shop B" })).toBeVisible();
  await follow(page, "/orders/o2");
  await expect(banner(page)).toContainText(kc(77));
  const answered = page.waitForResponse(/\/edits\/change-1$/);
  slow.release();
  await answered;
  await page.waitForTimeout(300);
  expect(await page.getByText("Change dropped", { exact: true }).count()).toBe(0);
  await expect(banner(page)).toContainText(kc(77));
  await expect(question(page)).toHaveCount(0);
});

const piece = (name: string, quantity = 1, options_label = "") => ({
  sku: name,
  name,
  options_label,
  quantity,
  total: money(1_000),
});
const event = (kind: string, data: unknown, actor = "u1") => ({
  kind,
  data,
  actor,
  at: "2026-12-24T09:15:00Z",
});
const many = Array.from({ length: 12 }, (_, i) => piece(`Thing ${i + 1}`));
const summary = (edit_id: string, more = {}) => ({
  edit_id,
  added: [piece("Cap", 1, "Blue")],
  removed: [],
  before: [piece("Shirt", 2)],
  after: [piece("Shirt", 2), piece("Cap", 1, "Blue")],
  old_total_minor: 70_000,
  new_total_minor: 85_000,
  currency: "CZK",
  ...more,
});
const ended = (edit_id: string) => ({
  edit_id,
  old_total_minor: 70_000,
  new_total_minor: 85_000,
});
const history = (page: Page, text: string) =>
  page.getByRole("listitem").filter({ has: page.getByText(text, { exact: true }) });

test("a colleague's change that waits already is a refusal in the dialog, and the page shows it", async ({
  page,
}) => {
  const server = await open(page);
  await change(page);
  await add(page, "Cap");
  await expect(result(page)).toContainText(kc(150));
  server.order.waiting = waits();
  server.order.version += 1;
  await confirm(page).click();
  await expect(alert(page)).toContainText("waits for the customer's payment");
  await expect(quantity(page, "Cap")).toHaveValue("1");
  await dialog(page).getByRole("button", { name: "Cancel" }).click();
  await expect(banner(page)).toContainText("+ 1 × Cap, Blue");
  await expect(opener(page)).toHaveCount(0);
});

test("the history names each change with who, when, items and totals", async ({ page }) => {
  const server = await open(page, { at: "/orders" });
  const { before: _before, after: _after, edit_id: _edit, ...old } = summary("");
  server.order.events = [
    event("items_changed", { ...old, removed: [piece("Hoodie")] }),
    event("change_waiting", summary("e1")),
    event("change_expired", ended("e1"), "system"),
    event("change_waiting", summary("e2")),
    event("change_dropped", ended("e2")),
    event("change_waiting", summary("e3")),
    event("items_changed", summary("e3", { added: many }), "customer"),
  ];
  await follow(page, "/orders/o1");
  const paid = history(page, "Extra payment received, items changed");
  await expect(paid).toContainText("Customer · Dec 24, 2026");
  await expect(paid.getByText("+ 1 × Thing 12", { exact: true })).toBeHidden();
  await paid.getByText("12 changed items").click();
  await expect(paid.getByText("+ 1 × Thing 12", { exact: true })).toBeVisible();
  await expect(paid).toContainText(/Total before .*700.*, after .*850/);
  await paid.getByText("All items before and after").click();
  await expect(paid.getByRole("list", { name: "Before" })).toHaveText("2 × Shirt");
  await expect(paid.getByRole("list", { name: "After" })).toContainText("1 × Cap, Blue");
  const lapsed = history(page, "The customer did not pay for the change in time");
  await expect(lapsed).toContainText("+ 1 × Cap, Blue");
  await expect(lapsed).toContainText("Automatic");
  await expect(history(page, "Change of the items dropped")).toContainText("You");
  await expect(history(page, "Change of the items waits for the payment")).toHaveCount(3);
  const first = history(page, "Items changed");
  await expect(first).toContainText("− 1 × Hoodie");
  await expect(first).toContainText(/Total before .*700/);
  await expect(first.getByText("All items before and after")).toHaveCount(0);
  await expectAccessible(page, "history", { within: "ol" });
});

test("a label, a refund and a cancellation refused by the shop say why in plain words", async ({
  page,
}) => {
  const server = await open(page, { at: "/orders" });
  server.order.more = { actions: { create_label: true, refund: true, cancel: true } };
  await follow(page, "/orders/o1");
  const main = page.getByRole("main");
  const asked = page.getByRole("dialog");
  server.refuseAction = problem(409, "change_waiting");
  await main.getByRole("button", { name: "Create label" }).click();
  await asked.getByRole("button", { name: "Create label" }).click();
  await expect(asked.getByRole("alert")).toContainText("waits for the customer's payment");
  await asked.getByRole("button", { name: "Cancel" }).click();
  server.refuseAction = problem(409, "refund_part_failed");
  await page.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Refund" }).click();
  await asked.getByLabel(/^Shirt/).fill("1");
  await expect(asked.getByRole("alert")).toContainText("Try that part again first");
  await asked.getByRole("button", { name: "Cancel" }).click();
  await page.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Cancel order" }).click();
  server.refuseAction = problem(409, "payment_in_progress");
  await asked.getByRole("button", { name: "Cancel order" }).click();
  await expect(asked.getByRole("alert")).toContainText("The customer is just paying.");
});

for (const [lang, more, refund, noBalance, rejected, tooLate, disputed, lookThere] of [
  [
    "cs",
    "Další akce",
    "Vrátit platbu",
    "není dost peněz na toto vrácení",
    "Poskytovatel platby odmítl vrácení peněz.",
    "lhůta uplynula",
    "otevřený spor",
    "Podívejte se do svého účtu u něj.",
  ],
  [
    "sk",
    "Ďalšie akcie",
    "Vrátiť platbu",
    "nie je dosť peňazí na toto vrátenie",
    "Poskytovateľ platby odmietol vrátenie peňazí.",
    "lehota uplynula",
    "otvorený spor",
    "Pozrite sa do svojho účtu u neho.",
  ],
  [
    "en",
    "More actions",
    "Refund",
    "does not hold enough money for this refund",
    "The payment provider rejected the refund.",
    "the time for it is over",
    "an open dispute about this payment",
    "Look into your account there.",
  ],
] as const)
  test(`staff read why the provider refused a refund in ${lang}`, async ({ page }) => {
    const server = await open(page, { at: "/orders", lang });
    server.order.more = { actions: { refund: true } };
    await follow(page, "/orders/o1");
    const asked = page.getByRole("dialog");
    for (const [code, text] of [
      ["refund_no_balance", noBalance],
      ["refund_rejected", rejected],
      ["refund_too_late", tooLate],
      ["refund_disputed", disputed],
      ["refund_look_there", lookThere],
    ] as const) {
      server.refuseAction = problem(409, code);
      await page.getByRole("button", { name: more }).click();
      await page.getByRole("menuitem", { name: refund }).click();
      await asked.getByLabel(/^Shirt/).fill("1");
      await expect(asked.getByRole("alert")).toContainText(text);
      await page.keyboard.press("Escape");
      await expect(asked).toHaveCount(0);
    }
  });

const received = (page: Page) =>
  page.locator("dt", { hasText: "Received" }).locator("xpath=following-sibling::dd[1]");

function payments(method: string, change?: { status: string; came?: number }, first = 70_000) {
  const attempt = (id: string, status: string, amount_minor: number, edit_id?: string) => ({
    id,
    status,
    amount_minor,
    edit_id,
    method,
    order_id: "o1",
    currency: "CZK",
    created_at: "2026-12-20T10:00:00Z",
    variable_symbol: method === "bank_transfer" ? "1001" : null,
  });
  const came = (attempt_id: string, amount_minor: number) => ({
    attempt_id,
    amount_minor,
    transfers: [{ booked_on: "2026-12-21", amount_minor }],
  });
  return {
    attempts: [
      attempt("a1", "succeeded", 70_000),
      ...(change ? [attempt("a2", change.status, 15_000, "e1")] : []),
    ],
    transfers:
      method === "bank_transfer"
        ? [came("a1", first), ...(change?.came ? [came("a2", change.came)] : [])]
        : [],
  };
}

for (const [what, change, amounts] of [
  ["no change", undefined, [700]],
  ["a waiting change", { status: "pending" }, [700]],
  ["a paid change", { status: "succeeded", came: 15_000 }, [700, 150]],
  ["a dropped or lapsed change", { status: "expired" }, [700]],
] as const)
  test(`with ${what} the payment card says what came in`, async ({ page }) => {
    const server = await open(page, { at: "/orders" });
    server.order.method = "bank_transfer";
    server.order.more = payments("bank_transfer", change);
    if (change?.status === "pending") server.order.waiting = waits();
    await follow(page, "/orders/o1");
    await expect(received(page)).toHaveText(amounts.map(kc));
    const second = server.orders[1];
    if (second) second.more = payments("stripe", change);
    await follow(page, "/orders/o2");
    await expect(page.getByRole("heading", { name: /1002/, level: 1 })).toBeVisible();
    await expect(page.getByRole("main")).toContainText("Online payment (Stripe)Paid");
    expect(await received(page).count()).toBe(0);
  });

test("an accepted shortfall stays on the page when money for a change came too late", async ({
  page,
}) => {
  const server = await open(page, { at: "/orders" });
  server.order.method = "bank_transfer";
  server.order.more = payments("bank_transfer", { status: "succeeded", came: 14_000 }, 69_000);
  server.order.exception = "late_payment";
  await follow(page, "/orders/o1");
  await expect(received(page)).toHaveText([kc(690), kc(140)]);
  await expect(page.getByText(/10\.00 shortfall accepted/)).toHaveCount(1);
  await expect(page.getByText(/shortfall accepted/)).toHaveCount(1);
});

const refund = (id: string, status: string, owed: boolean, amount: number) => ({
  id,
  status,
  owed,
  amount: money(amount),
  reason: "Broken",
  credit_note_id: "n1",
  created_by: "u1",
  created_at: "2026-12-23T10:00:00Z",
});
const refunds = (page: Page) => page.locator("#refunds").getByRole("listitem");

test("a failed part of a refund is still owed, says what waits for it, and is tried again once", async ({
  page,
}) => {
  const server = await open(page, { at: "/orders" });
  server.order.more = {
    ...payments("stripe", { status: "succeeded" }),
    refunds: [refund("r1", "succeeded", false, 7_900), refund("r2", "failed", true, 20_000)],
  };
  await follow(page, "/orders/o1");
  const failed = refunds(page).nth(1);
  await expect(failed).toContainText("This money is still owed to the customer.");
  await expect(failed).toContainText(
    "Other refunds, cancelling the order and cheaper changes wait",
  );
  await expect(refunds(page).first()).not.toContainText("still owed");
  await expectAccessible(page, "a failed refund", { within: "#refunds" });
  server.order.more = {
    ...server.order.more,
    refunds: [
      refund("r1", "succeeded", false, 7_900),
      refund("r2", "failed", false, 20_000),
      refund("r3", "succeeded", false, 20_000),
    ],
  };
  await failed.getByRole("button", { name: "Try again" }).click();
  await expect(refunds(page)).toHaveCount(3);
  await expect(page.locator("#refunds")).not.toContainText("still owed");
  await expect(page.locator("#refunds").getByRole("button")).toHaveCount(0);
  expect(server.retries).toEqual(["r2"]);
});

test("with one payment nothing waits for a failed refund, and staff without the right only read it", async ({
  page,
}) => {
  const server = await open(page, { at: "/orders", role: "staff" });
  server.order.more = {
    ...payments("stripe"),
    refunds: [refund("r1", "failed", true, 20_000)],
  };
  await follow(page, "/orders/o1");
  await expect(refunds(page)).toContainText("This money is still owed to the customer.");
  await expect(refunds(page)).not.toContainText("wait");
  await expect(refunds(page).getByRole("button")).toHaveCount(0);
});

test("money for a change that ended is not said to follow a cancelled order", async ({ page }) => {
  const server = await open(page, { at: "/orders" });
  server.order.events = [
    event("change_waiting", summary("e1")),
    event("change_expired", ended("e1"), "system"),
    event("exception", { exception: "late_payment" }, "system"),
  ];
  server.order.exception = "late_payment";
  server.order.more = {
    exception_money: {
      amount: money(15_000),
      to_return: money(15_000),
      on_its_way: money(0),
      by_hand: false,
    },
  };
  await follow(page, "/orders/o1");
  const main = page.getByRole("main");
  await expect(main).toContainText(/150.* came for a change of the items that had already ended/);
  await expect(history(page, "Paid after the change had ended")).toBeVisible();
  await expect(main).not.toContainText("after the order was cancelled");
});

for (const [lang, title, drop, keep, done, paid] of [
  [
    "cs",
    "Změna položek čeká na zaplacení",
    "Zrušit změnu",
    "Čekat dál",
    "Změna je zrušená",
    "Doplatek přišel, položky jsou změněné",
  ],
  [
    "sk",
    "Zmena položiek čaká na zaplatenie",
    "Zrušiť zmenu",
    "Čakať ďalej",
    "Zmena je zrušená",
    "Doplatok prišiel, položky sú zmenené",
  ],
  [
    "en",
    "A change of the items waits for the payment",
    "Drop change",
    "Keep waiting",
    "Change dropped",
    "Extra payment received, items changed",
  ],
] as const)
  test(`a waiting change is dropped on a phone by keyboard alone (${lang})`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const server = await open(page, { at: "/orders", lang });
    const long = piece("Mikina s velmi dlouhým názvem".repeat(4));
    server.order.waiting = waits({ added: [long, ...many] });
    server.order.events = [
      event("change_waiting", summary("e1", { added: many })),
      event("items_changed", summary("e1", { added: [long] }), "customer"),
    ];
    await follow(page, "/orders/o1");
    const region = page.getByRole("region", { name: title });
    await expect(region).toBeVisible();
    await expect(history(page, paid)).toBeVisible();
    if (process.env.SHOTS)
      await page.screenshot({ path: `${process.env.SHOTS}/phone-${lang}.png`, fullPage: true });
    expect(
      await page.getByRole("main").evaluate((main) => main.scrollWidth <= main.clientWidth),
    ).toBe(true);
    const ask = page.getByRole("dialog", { name: drop });
    await region.getByRole("button", { name: drop }).focus();
    await page.keyboard.press("Enter");
    await expect(ask).toBeVisible();
    await expectAccessible(page, `drop a change in ${lang}`);
    await page.keyboard.press("Escape");
    await expect(ask).toHaveCount(0);
    await expect(region.getByRole("button", { name: drop })).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(ask.getByRole("button", { name: keep })).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(ask.getByRole("button", { name: drop })).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page.getByText(done, { exact: true })).toBeVisible();
    await expect(region).toHaveCount(0);
    await expect(page.getByRole("main")).toBeFocused();
    expect(server.drops).toHaveLength(1);
  });

test("money that comes too late for an unpaid order nobody changed reads as before", async ({
  page,
}) => {
  const server = await open(page, { at: "/orders" });
  server.order.paid = false;
  server.order.exception = "late_payment";
  server.order.more = {
    exception_money: {
      amount: money(70_000),
      to_return: money(70_000),
      on_its_way: money(0),
      by_hand: false,
    },
  };
  await follow(page, "/orders/o1");
  await expect(page.getByRole("main")).toContainText("came after the order was cancelled");
});

async function typeThroughReload(
  page: Page,
  server: Awaited<ReturnType<typeof open>>,
  field: Locator,
  text: string,
) {
  await field.fill("");
  await field.pressSequentially(text.slice(0, 1));
  const before = server.reads;
  server.order.events = [...server.order.events, event("note", { note: `n${before}` })];
  for (const item of server.order.items) item.unit += 100;
  await page.clock.runFor(16_000);
  await expect.poll(() => server.reads).toBeGreaterThan(before);
  await expect(page.getByText(`n${before}`, { exact: true })).toBeAttached();
  await expect(field).toBeFocused();
  await page.keyboard.type(text.slice(1));
  await expect(field).toHaveValue(text);
}

test("a confirmation repeated after the customer paid does not say that the change waits", async ({
  page,
}) => {
  const server = await open(page);
  await change(page);
  await add(page, "Cap");
  await expect(result(page)).toContainText(kc(150));
  server.before = async (route) => {
    server.before = undefined;
    await route.abort();
    return true;
  };
  await confirm(page).click();
  await expect(alert(page)).toContainText("the change may already be made");
  server.order.waiting = undefined;
  server.order.events = [event("items_changed", summary("e1"), "customer")];
  await dialog(page).getByRole("button", { name: "Try again" }).click();
  await expect(page.getByText("The change is confirmed", { exact: true })).toBeVisible();
  await expect(banner(page)).toHaveCount(0);
  expect(await page.getByText(/change waits/i).count()).toBe(0);
});

test("the question about a change that ended meanwhile closes with a message and the focus", async ({
  page,
}) => {
  await page.clock.install();
  const server = await openWaiting(page);
  await dropButton(page).click();
  await expect(question(page).getByRole("button", { name: "Keep waiting" })).toBeFocused();
  server.order.waiting = undefined;
  await page.clock.runFor(16_000);
  await expect(question(page)).toHaveCount(0);
  await page.clock.runFor(1_000);
  await expect(page.getByRole("main").getByRole("status")).toContainText("no longer waits");
  await expect(page.getByRole("main")).toBeFocused();
  expect(server.drops).toHaveLength(0);
});

test("an open list in the history stays open when a new entry arrives", async ({ page }) => {
  await page.clock.install();
  const server = await openWaiting(page);
  server.order.events = [event("change_waiting", summary("e1", { added: many }))];
  await page.reload();
  const entry = history(page, "Change of the items waits for the payment");
  await entry.getByText("12 changed items").click();
  await entry.getByText("All items before and after").click();
  await expect(entry.getByRole("list", { name: "Before" })).toBeVisible();
  server.order.events = [...server.order.events, event("note", { note: "Called Jana" })];
  await page.clock.runFor(16_000);
  await expect(page.getByText("Called Jana", { exact: true })).toBeVisible();
  await expect(entry.getByRole("list", { name: "Before" })).toBeVisible();
  await expect(entry.getByText("+ 1 × Thing 12", { exact: true })).toBeVisible();
  await expect(entry.locator("summary").last()).toBeFocused();
});

test("typing goes on while the order is loaded again", async ({ page }) => {
  await page.clock.install();
  const server = await openWaiting(page);
  server.order.method = "bank_transfer";
  for (const item of server.order.items) item.quantity = 30;
  server.order.more = { actions: { refund: true, cancel: true } };
  await page.reload();
  await typeThroughReload(page, server, page.getByLabel("Note", { exact: true }), "Call Jana");
  const asked = page.getByRole("dialog");
  const more = async (name: string) => {
    await page.getByRole("button", { name: "More actions" }).click();
    await page.getByRole("menuitem", { name, exact: true }).click();
  };
  await more("Cancel order");
  await typeThroughReload(
    page,
    server,
    asked.getByLabel("Refund IBAN"),
    "CZ5508000000001234567899",
  );
  await asked.getByRole("button", { name: "Keep the order" }).click();
  await more("Refund");
  await typeThroughReload(page, server, asked.getByLabel(/^Shirt/), "12");
  await typeThroughReload(
    page,
    server,
    asked.getByLabel("Refund IBAN"),
    "CZ5508000000001234567899",
  );
});

test("a refund stays about the items staff see when the order changes meanwhile", async ({
  page,
}) => {
  await page.clock.install();
  const server = await openWaiting(page);
  server.order.more = { actions: { refund: true } };
  const asked: { lines?: unknown }[] = [];
  await page.route("**/refunds/preview", async (route) => {
    if (route.request().method() === "POST") asked.push(route.request().postDataJSON());
    await route.fallback();
  });
  await page.reload();
  await page.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Refund", exact: true }).click();
  const hoodie = page.getByRole("dialog").getByLabel(/^Hoodie/);
  await hoodie.fill("1");
  server.order.items = [
    { id: "o1-cap", sku: "CAP-1", name: "Cap", quantity: 1, unit: 15_000 },
    ...server.order.items,
  ];
  server.order.waiting = undefined;
  await page.clock.runFor(16_000);
  await expect(page.getByText("CAP-1", { exact: true })).toBeAttached();
  await expect(hoodie).toHaveValue("1");
  await page.getByRole("dialog").getByLabel("Reason").fill("Broken");
  await page.clock.runFor(1_000);
  await expect
    .poll(() => asked.at(-1)?.lines)
    .toEqual([{ order_line_id: "o1-hoodie", quantity: 1 }]);
  await page.getByRole("button", { name: "Refund everything" }).click();
  await page.clock.runFor(1_000);
  await expect
    .poll(() => asked.at(-1)?.lines)
    .toEqual([
      { order_line_id: "o1-cap", quantity: 1 },
      { order_line_id: "o1-shirt", quantity: 2 },
      { order_line_id: "o1-hoodie", quantity: 1 },
    ]);
});

test("typing goes on in the dialog when a colleague's change starts to wait", async ({ page }) => {
  await page.clock.install();
  const server = await open(page);
  server.order.method = "bank_transfer";
  for (const item of server.order.items) item.quantity = 30;
  server.order.more = {
    invoices: [
      {
        id: "i1",
        kind: "invoice",
        number: "F-77",
        issued_on: "2026-12-20",
        total: money(70_000),
        pdf_ready: false,
      },
    ],
  };
  await page.reload();
  await change(page);
  await typeThroughReload(page, server, quantity(page, "Shirt"), "12");
  const iban = dialog(page).getByLabel("Refund IBAN");
  await expect(iban).toBeVisible();
  await typeThroughReload(page, server, iban, "CZ5508000000001234567899");
  await dialog(page).getByRole("searchbox").fill("");
  server.order.waiting = waits();
  await typeThroughReload(page, server, dialog(page).getByRole("searchbox"), "Cap");
});

test("a bank transfer asks for the account, and a refused one is named there", async ({ page }) => {
  const server = await open(page);
  server.order.method = "bank_transfer";
  await page.reload();
  await change(page);
  await quantity(page, "Shirt").fill("1");
  const iban = dialog(page).getByLabel("Refund IBAN");
  await expect(result(page)).toContainText("Goes back by bank transfer");
  await confirm(page).click();
  await expect(iban).toBeFocused();
  await expect(iban).toHaveAccessibleDescription(/Enter the account the money goes back to/);
  await iban.fill("cz65 0800 0000 1920 0014 5398");
  server.refuse = problem(422, "invalid_iban");
  await confirm(page).click();
  await expect(iban).toHaveAccessibleDescription(/not valid/);
  await expect(iban).toHaveValue("cz65 0800 0000 1920 0014 5398");
  await expect(quantity(page, "Shirt")).toHaveValue("1");
  server.refuse = undefined;
  await iban.fill("CZ65 0800 0000 1920 0014 5399");
  await confirm(page).click();
  await expect(dialog(page)).toHaveCount(0);
  expect(server.posts.at(-1)?.body.iban).toBe("CZ6508000000192000145399");
});

test("staff who may not send money back see why, and may still swap for the same money", async ({
  page,
}) => {
  const server = await open(page, { role: "staff" });
  await change(page);
  await quantity(page, "Shirt").fill("1");
  await expect(alert(page)).toContainText("only an admin or the owner can confirm");
  await confirm(page).click({ force: true });
  expect(server.posts).toHaveLength(0);
  server.prices[CAP.variant_id] = 10_000;
  await add(page, "Cap");
  await expect(result(page)).toContainText("+ 1 × Cap");
  await expect(alert(page)).toHaveCount(0);
  await confirm(page).click();
  await expect(dialog(page)).toHaveCount(0);
  expect(server.posts).toHaveLength(1);
});

test("a price that changed meanwhile is shown first and needs a new confirmation", async ({
  page,
}) => {
  const server = await open(page);
  await change(page);
  await quantity(page, "Hoodie").fill("0");
  await add(page, "Cap");
  await expect(result(page)).toContainText(kc(350));
  server.prices[CAP.variant_id] = 20_000;
  await confirm(page).click();
  await expect(alert(page)).toContainText("Check the new result and confirm again");
  await expect(result(page)).toContainText(kc(400));
  expect(server.order.version).toBe(1);
  await page.waitForTimeout(300);
  expect(server.posts).toHaveLength(1);
  await confirm(page).click();
  await expect(dialog(page)).toHaveCount(0);
  expect(server.order.version).toBe(2);
});

test("an item somebody else removed meanwhile leaves the dialog, the rest stays", async ({
  page,
}) => {
  const server = await open(page);
  await change(page);
  await quantity(page, "Shirt").fill("1");
  await quantity(page, "Hoodie").fill("0");
  await expect(alert(page)).toHaveCount(0);
  await add(page, "Cap");
  await expect(result(page)).toContainText("+ 1 × Cap");
  server.order.items = server.order.items.filter((i) => i.name !== "Hoodie");
  server.order.version += 1;
  await confirm(page).click();
  await expect(quantity(page, "Hoodie")).toHaveCount(0);
  await expect(quantity(page, "Shirt")).toHaveValue("1");
  await expect(quantity(page, "Cap")).toHaveValue("1");
  expect(server.order.version).toBe(2);
});

test("a lost answer locks the form, and trying again makes the one change", async ({ page }) => {
  const server = await open(page);
  server.order.paid = false;
  await page.reload();
  await change(page);
  await add(page, "Cap");
  await expect(result(page)).toContainText("+ 1 × Cap");
  const asked = server.previews.length;
  server.before = async (route) => {
    server.before = undefined;
    await route.abort();
    return true;
  };
  await confirm(page).click();
  await expect(alert(page)).toContainText("the change may already be made");
  await expect(quantity(page, "Cap")).toBeDisabled();
  await page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));
  await page.waitForTimeout(300);
  await expect(result(page)).toContainText("+ 1 × Cap");
  expect(server.previews).toHaveLength(asked);
  server.before = async (route) => {
    server.before = undefined;
    const headers = { "access-control-allow-origin": new URL(page.url()).origin };
    await route.fulfill({ ...problem(429, "rate_limited"), headers });
    return true;
  };
  const again = dialog(page).getByRole("button", { name: "Try again" });
  await again.click();
  await expect.poll(() => server.posts.length).toBe(2);
  await expect(alert(page)).toContainText("the change may already be made");
  await expect(quantity(page, "Cap")).toBeDisabled();
  await again.click();
  await expect(dialog(page)).toHaveCount(0);
  expect(server.posts).toHaveLength(3);
  for (const post of server.posts) expect(post).toEqual(server.posts[0]);
  expect(server.order.version).toBe(2);
  expect(server.order.items.map((i) => i.name)).toEqual(["Shirt", "Hoodie", "Cap"]);
});

test("a request that never arrived while the order changed is refused, shown anew and sent once", async ({
  page,
}) => {
  const server = await open(page);
  server.order.paid = false;
  await page.reload();
  await change(page);
  await add(page, "Cap");
  await expect(result(page)).toContainText(kc(850));
  server.lose = true;
  await confirm(page).click();
  await expect(alert(page)).toContainText("the change may already be made");
  for (const item of server.order.items) if (item.name === "Hoodie") item.quantity = 2;
  server.order.version += 1;
  await dialog(page).getByRole("button", { name: "Try again" }).click();
  await expect(alert(page)).toContainText("Check the new result and confirm again");
  await expect(result(page)).toContainText("1,350.00");
  await expect(quantity(page, "Cap")).toBeEnabled();
  expect(server.order.version).toBe(2);
  await confirm(page).click();
  await expect(dialog(page)).toHaveCount(0);
  const [first, retry, confirmed] = server.posts;
  expect(server.posts).toHaveLength(3);
  expect(retry).toEqual(first);
  expect(confirmed?.key).not.toBe(first?.key);
  expect(server.order.items.map((i) => [i.name, i.quantity])).toEqual([
    ["Shirt", 2],
    ["Hoodie", 2],
    ["Cap", 1],
  ]);
});

async function loseCap(page: Page) {
  const server = await open(page);
  server.order.paid = false;
  await page.reload();
  await change(page);
  await add(page, "Cap");
  await expect(result(page)).toContainText("+ 1 × Cap");
  server.before = async (route) => {
    server.before = undefined;
    await route.abort();
    return true;
  };
  await confirm(page).click();
  await expect(alert(page)).toContainText("check the items of the order before");
  return server;
}

async function startsFromTheOrder(page: Page) {
  await change(page);
  await expect(quantity(page, "Cap")).toHaveValue("1");
  await expect(quantity(page, "Cap")).toBeEnabled();
  await expect(result(page)).toContainText("Change a quantity or add an item");
  await expect(alert(page)).toHaveCount(0);
}

test("closed after a lost answer, the dialog opens again only with the items of now", async ({
  page,
}) => {
  const server = await loseCap(page);
  const slow = held();
  server.details = slow.until;
  await dialog(page).getByRole("button", { name: "Close" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await expect(opener(page)).toBeDisabled();
  slow.release();
  await expect(opener(page)).toBeFocused();
  await startsFromTheOrder(page);
  expect(server.posts).toHaveLength(1);
});

test("closed after a lost answer, an order that does not load offers no change", async ({
  page,
}) => {
  const server = await loseCap(page);
  server.broken = true;
  await dialog(page).getByRole("button", { name: "Close" }).click();
  const again = page.getByRole("main").getByRole("button", { name: "Try again" });
  await expect(again).toBeVisible();
  await expect(opener(page)).toHaveCount(0);
  server.broken = false;
  await again.click();
  await startsFromTheOrder(page);
  expect(server.posts).toHaveLength(1);
});

test("an item that was put back is no change, also after somebody else changed it", async ({
  page,
}) => {
  const server = await open(page);
  server.order.paid = false;
  await page.reload();
  await change(page);
  await dialog(page).getByRole("button", { name: "Remove Shirt" }).click();
  await dialog(page).getByRole("button", { name: "Put back Shirt" }).click();
  await quantity(page, "Shirt").fill(" 2 ");
  await add(page, "Cap");
  await expect(result(page)).toContainText("+ 1 × Cap");
  for (const item of server.order.items) if (item.name === "Shirt") item.quantity = 1;
  server.order.version += 1;
  await confirm(page).click();
  await expect(alert(page)).toContainText("Check the new result");
  await expect(quantity(page, "Shirt")).toHaveValue("1");
  await expect(result(page)).toContainText(kc(750));
  await expect(result(page)).not.toContainText("× Shirt");
});

test("somebody else made the same change: staff read that nothing is left to do", async ({
  page,
}) => {
  const server = await open(page);
  await change(page);
  await quantity(page, "Shirt").fill("1");
  await expect(result(page)).toContainText(kc(600));
  for (const item of server.order.items) if (item.name === "Shirt") item.quantity = 1;
  server.order.version += 1;
  await confirm(page).click();
  await expect(alert(page)).toHaveText("The order already has these items.");
  await expect(confirm(page)).toHaveAttribute("aria-disabled", "true");
});

test("a refused lower quantity and one product on two lines are named at their items", async ({
  page,
}) => {
  const server = await open(page);
  for (const item of server.order.items)
    if (item.name === "Shirt") Object.assign(item, { quantity: 3, refunded: 2 });
  server.order.items.push({ id: "o1-cap", ...CAP, variant: CAP.variant_id, quantity: 1 });
  await page.reload();
  await change(page);
  await quantity(page, "Hoodie").fill("0");
  await quantity(page, "Shirt").fill("1");
  await expect(quantity(page, "Shirt")).toHaveAccessibleDescription(/already refunded/);
  await expect(quantity(page, "Hoodie")).not.toHaveAccessibleDescription(/already refunded/);
  await quantity(page, "Shirt").fill("3");
  const caps = quantity(page, "Cap");
  await caps.fill("4");
  await add(page, "Cap");
  await caps.nth(1).fill("3");
  for (const cap of [caps.first(), caps.nth(1)])
    await expect(cap).toHaveAccessibleDescription(/not enough pieces/);
});

test("what is sold out is named at its item, and what staff entered stays", async ({ page }) => {
  const server = await open(page);
  server.soldOut.add(SCARF.variant_id);
  await change(page);
  await quantity(page, "Hoodie").fill("0");
  await add(page, "Cap");
  await add(page, "Scarf");
  await expect(quantity(page, "Scarf")).toHaveAccessibleDescription(/not enough pieces/);
  await expect(quantity(page, "Cap")).not.toHaveAccessibleDescription(/not enough pieces/);
  await expect(alert(page)).toContainText("not enough pieces");
  await expect(quantity(page, "Hoodie")).toHaveValue("0");
  await dialog(page).getByRole("button", { name: "Remove Scarf" }).click();
  await expect(dialog(page).getByRole("searchbox")).toBeFocused();
  await expect(result(page)).toContainText(kc(350));
});

test("an order that cannot be changed gives the reason instead of the button", async ({ page }) => {
  const server = await open(page);
  await expect(page.getByRole("button", { name: "Change items" })).toBeVisible();
  server.order.locked = "label_exists";
  await page.reload();
  await expect(page.getByRole("main")).toContainText(
    "Items cannot be changed. The order has a parcel label. Cancel the label first.",
  );
  await expect(page.getByRole("button", { name: "Change items" })).toHaveCount(0);
});

for (const [what, answer] of [
  ["a server error", problem(500, "internal")],
  ["a refusal nobody knows", problem(409, "something_new")],
  ["a price instead of a refusal", { status: 200, json: {} }],
] as const)
  test(`${what} offers no change, and the rest of the order stays`, async ({ page }) => {
    const server = await open(page);
    await expect(opener(page)).toBeVisible();
    server.probe = async () => answer;
    await page.reload();
    await expect(page.getByRole("main")).toContainText("could not find out whether the items");
    await expect(opener(page)).toHaveCount(0);
    await expect(page.getByRole("main")).toContainText("HOODIE-1");
    server.probe = undefined;
    await page.getByRole("main").getByRole("button", { name: "Try again" }).click();
    await expect(opener(page)).toBeVisible();
  });

test("an order opened again is checked again", async ({ page }) => {
  const server = await open(page);
  await expect(opener(page)).toBeVisible();
  await follow(page, "/orders");
  await expect(page.getByRole("heading", { name: "Orders", level: 1 })).toBeVisible();
  server.order.locked = "label_exists";
  await follow(page, "/orders/o1");
  await expect(page.getByRole("main")).toContainText("Cancel the label first.");
  await expect(opener(page)).toHaveCount(0);
});

test("a slow check holds up nothing and does not land on another order", async ({ page }) => {
  const server = await open(page);
  await expect(opener(page)).toBeVisible();
  const slow = held();
  server.probe = async () => {
    server.probe = undefined;
    await slow.until;
    return problem(422, "nothing_to_change");
  };
  await page.reload();
  await expect(page.getByRole("main")).toContainText("HOODIE-1");
  await expect(opener(page)).toHaveCount(0);
  const second = server.orders[1];
  if (second) second.locked = "order_shipped";
  await follow(page, "/orders/o2");
  await expect(page.getByRole("main")).toContainText("The parcel has already left.");
  const answered = page.waitForResponse(/\/orders\/o1\/edits\/preview$/);
  slow.release();
  await answered;
  await page.waitForTimeout(300);
  expect(await opener(page).count()).toBe(0);
});

for (const [carrier, reason] of [
  ["personal_pickup", "The goods are ready for pickup or already handed over."],
  ["packeta_pickup", "The parcel has already left."],
] as const)
  test(`locked items of an order with ${carrier} say why`, async ({ page }) => {
    const server = await open(page);
    server.order.carrier = carrier;
    server.order.locked = "order_shipped";
    await page.reload();
    await expect(page.getByRole("main")).toContainText(reason);
    await expect(opener(page)).toHaveCount(0);
  });

test("a change, a label and a cancellation on the page ask again", async ({ page }) => {
  const server = await open(page);
  const main = page.getByRole("main");
  await main.getByRole("button", { name: "Create label" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Create label" }).click();
  await expect(main).toContainText("Cancel the label first.");
  await expect(opener(page)).toHaveCount(0);
  await page.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Cancel label" }).click();
  await change(page);
  await quantity(page, "Shirt").fill("1");
  await expect(result(page)).toContainText(kc(600));
  server.before = async () => {
    server.before = undefined;
    server.order.locked = "invoice_pending";
    return false;
  };
  await confirm(page).click();
  await expect(main).toContainText("An invoice of this order is just being issued.");
  await page.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Cancel order" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Cancel order" }).click();
  await expect(main).toContainText("Items cannot be changed. The order is cancelled.");
});

test("a label made meanwhile is a refusal in the dialog, not a lost form", async ({ page }) => {
  const server = await open(page);
  await change(page);
  await quantity(page, "Shirt").fill("1");
  await expect(result(page)).toContainText(kc(600));
  server.order.locked = "label_exists";
  await confirm(page).click();
  await expect(alert(page)).toContainText("Cancel the label first");
  await expect(quantity(page, "Shirt")).toHaveValue("1");
});

test("only the answer to the last quantity counts", async ({ page }) => {
  const server = await open(page);
  await change(page);
  const slow = held();
  server.before = async () => {
    server.before = undefined;
    await slow.until;
    return false;
  };
  await quantity(page, "Shirt").fill("0");
  await expect.poll(() => server.previews.length).toBe(1);
  await quantity(page, "Shirt").fill("1");
  await expect(result(page)).toContainText(kc(600));
  slow.release();
  await page.waitForTimeout(300);
  await expect(result(page)).toContainText(kc(600));
  await expect(result(page)).toContainText("− 1 × Shirt");
});

test("a late answer does not reach another order in another shop", async ({ page }) => {
  const server = await open(page);
  await change(page);
  await quantity(page, "Shirt").fill("1");
  await expect(result(page)).toContainText(kc(600));
  const slow = held();
  server.before = async () => {
    server.before = undefined;
    await slow.until;
    return false;
  };
  await confirm(page).click();
  await expect(quantity(page, "Shirt")).toBeDisabled();
  await follow(page, "/orders");
  await page.getByRole("button", { name: /^Shop: / }).click();
  await page.getByRole("menuitem", { name: "Shop B" }).click();
  await expect(page.getByRole("button", { name: "Shop: Shop B" })).toBeVisible();
  await follow(page, "/orders/o2");
  await change(page);
  await quantity(page, "Hoodie").fill("0");
  await expect(result(page)).toContainText(kc(200));
  const answered = page.waitForResponse(/\/orders\/o1\/edits$/);
  slow.release();
  await answered;
  await page.waitForTimeout(400);
  await expect(quantity(page, "Hoodie")).toHaveValue("0");
  expect(await page.getByText("Items changed", { exact: true }).count()).toBe(0);
  expect(server.posts.map((post) => post.shop)).toEqual(["a"]);
});

for (const [lang, title, field, note] of [
  ["en", "Change items", "Quantity: Shirt", "Goes back the way it was paid"],
  ["cs", "Změnit položky", "Počet kusů: Shirt", "Vrátí se tak, jak se platilo"],
  ["sk", "Zmeniť položky", "Počet kusov: Shirt", "Vráti sa tak, ako sa platilo"],
] as const)
  test(`on a phone, by keyboard alone, in ${lang}`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 664 });
    const server = await open(page, { lang });
    const box = page.getByRole("dialog", { name: title });
    await page.getByRole("button", { name: title }).focus();
    await page.keyboard.press("Enter");
    await expect(box).toBeVisible();
    const shirt = box.getByLabel(field, { exact: true });
    for (let i = 0; i < 10 && !(await shirt.evaluate((el) => el === document.activeElement)); i++)
      await page.keyboard.press("Tab");
    await page.keyboard.press("ControlOrMeta+A");
    await page.keyboard.type("1");
    await expect(box).toContainText(note);
    await expect(box.getByRole("button").last()).toBeInViewport({ ratio: 1 });
    await expectAccessible(page, `change items ${lang}`);
    const wide = await box.evaluate((el) => el.scrollWidth - el.clientWidth);
    expect(wide).toBeLessThanOrEqual(0);
    await page.screenshot({ path: test.info().outputPath(`phone-${lang}.png`) });
    for (let i = 0; i < 20 && server.posts.length === 0; i++) {
      await page.keyboard.press("Tab");
      const last = await page.evaluate(() => {
        const buttons = Array.from(document.querySelectorAll("[role=dialog] button"));
        return document.activeElement === buttons.at(-1);
      });
      if (last) {
        await page.keyboard.press("Enter");
        break;
      }
    }
    await expect(box).toHaveCount(0);
    expect(server.posts).toHaveLength(1);
    await expect(page.getByRole("button", { name: title })).toBeFocused();
  });

for (const moment of ["checked", "sent"] as const)
  test(`New order: customer details that arrive while it is ${moment} make no second order`, async ({
    page,
  }) => {
    const server = await open(page, { at: "/orders/new" });
    await page.getByRole("searchbox", { name: "Find a product by name or SKU" }).fill("Cap");
    await page.getByRole("button", { name: /^Cap/ }).click();
    const details = held();
    server.details = details.until;
    await page
      .getByRole("searchbox", { name: "Find a customer who already ordered" })
      .fill("jana@example.test");
    await page
      .getByRole("button", { name: /Jana Nováková/ })
      .first()
      .click();
    await page.getByLabel("Email", { exact: true }).fill("typed@example.test");
    const arrive = async () => {
      details.release();
      await page.waitForTimeout(500);
    };
    if (moment === "checked") server.check = arrive;
    server.before = async (route) => {
      if (moment === "sent") await arrive();
      server.before = undefined;
      await route.abort();
      return true;
    };
    const create = page.getByRole("button", { name: "Create order" });
    await create.click();
    await expect(page.getByRole("alert")).toContainText("the order may already exist");
    await create.click();
    await expect.poll(() => server.posts.length).toBe(2);
    expect(server.posts[1]).toEqual(server.posts[0]);
  });

test("New order: customer details that arrived while it was refused are filled in", async ({
  page,
}) => {
  const server = await open(page, { at: "/orders/new" });
  await page.getByRole("searchbox", { name: "Find a product by name or SKU" }).fill("Cap");
  await page.getByRole("button", { name: /^Cap/ }).click();
  const details = held();
  server.details = details.until;
  await page
    .getByRole("searchbox", { name: "Find a customer who already ordered" })
    .fill("jana@example.test");
  await page
    .getByRole("button", { name: /Jana Nováková/ })
    .first()
    .click();
  await page.getByLabel("Email", { exact: true }).fill("typed@example.test");
  server.refuse = problem(409, "insufficient_stock");
  server.before = async () => {
    details.release();
    await page.waitForTimeout(500);
    return false;
  };
  await page.getByRole("button", { name: "Create order" }).click();
  await expect(page.getByRole("alert")).toContainText("not enough stock");
  await expect(page.getByLabel("Email", { exact: true })).toHaveValue("typed@example.test");
  await expect(page.getByLabel("Street", { exact: true })).toHaveValue("Dlouhá 12");
});

type Refunding = Answer | "lost";

const refundPlan = {
  lines: [{ kind: "goods", name: "Shirt", quantity: 1, amount: money(10_000) }],
  amount: money(10_000),
  limited_from: null,
  full: false,
};
const refundOutcome = (status: string, provider_ref: string | null) => ({
  refund: {
    id: "r1",
    order_id: "o1",
    attempt_id: "a1",
    amount_minor: 10_000,
    currency: "CZK",
    status,
    provider_ref,
  },
  credit_note_id: provider_ref && "n1",
  plan: refundPlan,
});
const unconfirmed = refundOutcome("pending", null);

async function answersRefunds(page: Page, path: string, answers: Refunding[]) {
  const posts: { key?: string; body: unknown }[] = [];
  await page.route(`**/admin/v1/${path}`, async (route) => {
    const request = route.request();
    if (request.method() !== "POST") return route.fallback();
    posts.push({ key: request.headers()["idempotency-key"], body: request.postDataJSON() });
    const answer = answers.shift();
    if (!answer || answer === "lost") return route.abort();
    const headers = { "access-control-allow-origin": new URL(page.url()).origin };
    return route.fulfill({ ...answer, headers });
  });
  return posts;
}

async function refundsAShirt(page: Page, answers: Refunding[], lang = "en") {
  const server = await open(page, { at: "/orders", lang });
  server.order.more = { actions: { refund: true } };
  await answersRefunds(
    page,
    "orders/o1/refunds/preview",
    Array.from({ length: 9 }, () => ({ status: 200, json: refundPlan })),
  );
  const posts = await answersRefunds(page, "orders/o1/refunds", answers);
  await follow(page, "/orders/o1");
  const [more, name] = {
    cs: ["Další akce", "Vrátit platbu"],
    sk: ["Ďalšie akcie", "Vrátiť platbu"],
  }[lang] ?? ["More actions", "Refund"];
  await page.getByRole("button", { name: more }).click();
  await page.getByRole("menuitem", { name, exact: true }).click();
  const asked = page.getByRole("dialog");
  await asked.getByLabel(/^Shirt/).fill("1");
  await expect(asked.getByRole("group", { name, exact: true })).toHaveCount(0);
  const send = asked.getByRole("button", { name, exact: true });
  await send.click();
  return { asked, posts, send };
}

for (const [lang, recorded, check] of [
  ["cs", "zaznamenáno", "Zjistit stav"],
  ["sk", "zaznamenané", "Zistiť stav"],
  ["en", "is recorded", "Check the status"],
] as const)
  test(`a refund the provider has not confirmed says so and offers no second press in ${lang}`, async ({
    page,
  }) => {
    const { asked, posts, send } = await refundsAShirt(
      page,
      [{ status: 201, json: unconfirmed }],
      lang,
    );
    await expect(asked.getByRole("status")).toContainText(recorded);
    await expect(asked.getByRole("status")).toContainText(/100/);
    await expect(asked.getByRole("status")).toContainText(check);
    await expect(send).toHaveCount(0);
    await expect(asked.locator("form")).toHaveCount(0);
    expect(posts).toHaveLength(1);
    await expectAccessible(page, "an unconfirmed refund");
  });

test("without an answer the refund form is locked, and trying again asks about the same refund", async ({
  page,
}) => {
  const { asked, posts } = await refundsAShirt(page, [
    "lost",
    problem(429, "rate_limited"),
    problem(503, "service_unavailable"),
    { status: 201, json: refundOutcome("succeeded", "p1") },
  ]);
  const again = asked.getByRole("button", { name: "Try again" });
  for (const sent of [1, 2, 3]) {
    await expect.poll(() => posts.length).toBe(sent);
    await expect(asked.getByRole("alert")).toContainText("the money goes back only once");
    await expect(asked.getByLabel(/^Shirt/)).toBeDisabled();
    await expect(asked.getByRole("button", { name: "Refund", exact: true })).toHaveCount(0);
    if (sent === 1) {
      await expectAccessible(page, "a refund without an answer");
      const body = asked.getByRole("group", { name: "Refund", exact: true });
      await tabTo(page, body, 5);
      await page.keyboard.press("End");
      await expect.poll(() => body.evaluate((el) => el.scrollTop)).toBeGreaterThan(0);
    }
    await again.click();
  }
  await expect(asked.getByRole("status")).toContainText("Refund submitted");
  await expect(again).toHaveCount(0);
  expect(posts).toHaveLength(4);
  expect(posts[0]?.key).toBeTruthy();
  for (const post of posts) expect(post).toEqual(posts[0]);
});

test("after a clear no the next press is a new refund", async ({ page }) => {
  const { asked, posts, send } = await refundsAShirt(page, [
    problem(409, "refund_rejected"),
    "lost",
    problem(409, "refund_rejected"),
    { status: 201, json: refundOutcome("succeeded", "p1") },
  ]);
  await expect(asked.getByRole("alert")).toContainText("rejected the refund");
  await expect(asked.getByLabel(/^Shirt/)).toBeEnabled();
  await send.click();
  await asked.getByRole("button", { name: "Try again" }).click();
  await expect(asked.getByRole("alert")).toContainText("rejected the refund");
  await expect(asked.getByLabel(/^Shirt/)).toBeEnabled();
  await send.click();
  await expect(asked.getByRole("status")).toContainText("Refund submitted");
  const [refused, lost, answered, made] = posts.map((post) => post.key);
  expect(new Set([refused, lost, made]).size).toBe(3);
  expect(answered).toBe(lost);
});

test("a cancelled order and a return say that their refund is not confirmed yet", async ({
  page,
}) => {
  const server = await open(page, { at: "/orders" });
  const at = "2026-12-23T10:00:00Z";
  server.order.more = {
    actions: { cancel: true },
    withdrawals: [
      {
        ...{ id: "w1", order_id: "o1", order_number: "1001", email: "jana@example.test" },
        ...{ status: "open", refund: "due", channel: "web", declaration: "x", late: false },
        ...{ refunded_elsewhere: 0, refund_on_its_way: 0, refund_failed: 0 },
        ...{ owed: true, overdue: false, amount: money(10_000) },
        ...{ declared_at: at, refund_due_at: at, goods_received_at: at },
        lines: [],
      },
    ],
  };
  await answersRefunds(page, "withdrawals/w1/refund", [{ status: 201, json: unconfirmed }]);
  await answersRefunds(page, "orders/o1/cancel", [{ status: 200, json: { refund: unconfirmed } }]);
  await follow(page, "/orders/o1");
  const asked = page.getByRole("dialog");
  const main = page.getByRole("main");
  await main
    .getByRole("button", { name: /^Refund/ })
    .first()
    .click();
  await asked.getByRole("button", { name: /^Refund/ }).click();
  await expect(asked).toHaveCount(0);
  await expect(page.getByText(/is recorded.*has not confirmed it yet/)).toBeVisible();
  await page.getByRole("button", { name: "More actions", exact: true }).click();
  await page.getByRole("menuitem", { name: "Cancel order" }).click();
  await asked.getByRole("button", { name: "Cancel order" }).click();
  const waits = main.getByText(/is recorded.*has not confirmed it yet/);
  await expect(waits).toBeVisible();
  server.order.more = { refunds: [refund("r1", "pending", false, 10_000)] };
  await page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));
  await expect(main.getByRole("button", { name: "Check the status" })).toBeVisible();
  await expect(waits).toBeVisible();
  server.order.more = { refunds: [refund("r1", "succeeded", false, 10_000)] };
  await page.evaluate(() => window.dispatchEvent(new Event("visibilitychange")));
  await expect(main.getByRole("button", { name: "Check the status" })).toHaveCount(0);
  await expect(waits).toHaveCount(0);
});
