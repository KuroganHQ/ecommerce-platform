import { expect, type Page, type Route, test } from "@playwright/test";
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
    paid: true,
    items: [
      { id: `${id}-shirt`, sku: "SHIRT-1", name: "Shirt", quantity: 2, unit: 10_000 },
      { id: `${id}-hoodie`, sku: "HOODIE-1", name: "Hoodie", quantity: 1, unit: 50_000 },
    ] as Item[],
    locked: undefined as string | undefined,
    events: [] as unknown[],
    waiting: undefined as Waiting | undefined,
    dropped: [] as string[],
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
    made: new Map<string, unknown>(),
    refuse: undefined as Answer | undefined,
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
      },
      shipping: { carrier: "ppl", name: "PPL" },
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
        items: orders.map((o) => ({ ...view(o).order, customer_name: "Jana Nováková" })),
      });
    if (!order) return ok({ items: [], next_cursor: null });
    if (!action) {
      await state.details;
      if (state.broken) return send(problem(500, "internal"));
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
  await expect(result(page)).toContainText("Goes back to the card");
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
  await expect(page.getByText("The change waits for the payment", { exact: true })).toBeVisible();
  await expect(banner(page)).toContainText("+ 1 × Cap");
  await expect(banner(page)).toContainText(kc(150));
  expect(server.posts).toHaveLength(1);
  await expect(page.getByRole("main")).toContainText(kc(700));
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
  ["en", "Change items", "Quantity: Shirt", "Goes back to the card"],
  ["cs", "Změnit položky", "Počet kusů: Shirt", "Vrátí se na kartu"],
  ["sk", "Zmeniť položky", "Počet kusov: Shirt", "Vráti sa na kartu"],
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
