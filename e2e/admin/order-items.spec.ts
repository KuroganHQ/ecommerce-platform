import { expect, type Page, type Route, test } from "@playwright/test";
import { expectAccessible } from "./support";

type Change = {
  lines?: { order_line_id: string; quantity: number }[];
  add?: { variant_id: string; quantity: number }[];
};
type Item = { id: string; sku: string; name: string; quantity: number; unit: number };
type Answer = { status: number; json: unknown };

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
  };
}
type Order = ReturnType<typeof newOrder>;

/** The admin in front of a server that answers from memory: no shop, no stack, any origin. */
async function open(page: Page, { role = "owner", lang = "en" } = {}) {
  const orders = [newOrder("o1", "1001"), newOrder("o2", "1002")];
  const state = {
    orders,
    order: orders[0] as Order,
    prices: { [CAP.variant_id]: CAP.unit, [SCARF.variant_id]: SCARF.unit } as Record<string, number>,
    soldOut: new Set<string>(),
    previews: [] as Change[],
    posts: [] as { key?: string; shop?: string; body: Record<string, unknown> }[],
    made: new Map<string, unknown>(),
    refuse: undefined as Answer | undefined,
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
    const removed: unknown[] = [];
    const add = [...(change.add ?? [])];
    const items = order.items.flatMap((item) => {
      const to = change.lines?.find((l) => l.order_line_id === item.id)?.quantity ?? item.quantity;
      if (to < item.quantity) removed.push(shown(item, item.quantity - to));
      if (to > item.quantity) add.push({ variant_id: item.id, quantity: to - item.quantity });
      return to ? [{ ...item, quantity: Math.min(to, item.quantity) }] : [];
    });
    if (change.lines?.some((l) => !order.items.some((i) => i.id === l.order_line_id)))
      return problem(409, "order_changed");
    if (!add.length && !removed.length) return problem(422, "nothing_to_change");
    if (add.some((l) => state.soldOut.has(l.variant_id))) return problem(409, "insufficient_stock");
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
    if (order.paid && after > before) return problem(409, "total_higher");
    const back = order.paid ? before - after : 0;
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
        needs_iban: back > 0 && order.method === "bank_transfer",
        documents,
        confirmation: JSON.stringify([order.version, next, before, after]),
      },
    };
  };
  const view = (o: Order) => ({
    actions: {},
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
    if (!order) return ok({ items: [], next_cursor: null });
    if (!action) return ok(view(order));
    if (action === "edits/preview") {
      const change = request.postDataJSON() as Change;
      const probe = !change.lines?.length && !change.add?.length;
      if (!probe) state.previews.push(change);
      if (!probe && (await state.before?.(route))) return;
      return send(price(order, change));
    }
    if (action !== "edits") return ok({ items: [] });
    const body = request.postDataJSON() as Record<string, unknown>;
    const key = request.headers()["idempotency-key"];
    state.posts.push({ key, shop: request.headers()["x-tenant-id"], body });
    const answer = (): Answer => {
      if (key && state.made.has(key)) return { status: 200, json: state.made.get(key) };
      if (state.refuse) return state.refuse;
      const priced = price(order, body.changes as Change);
      if (!priced.items) return priced;
      const preview = priced.json as { confirmation: string };
      if (preview.confirmation !== body.confirmation)
        return problem(409, "order_changed", { preview });
      order.items = priced.items;
      order.version += 1;
      if (key) state.made.set(key, preview);
      return priced;
    };
    const result = answer();
    if (await state.before?.(route)) return;
    return send(result);
  });
  await page.goto("/orders/o1");
  return state;
}

const dialog = (page: Page) => page.getByRole("dialog", { name: "Change items" });
const quantity = (page: Page, name: string) =>
  dialog(page).getByLabel(`Quantity: ${name}`, { exact: true });
const confirm = (page: Page) => dialog(page).getByRole("button", { name: "Confirm change" });
const result = (page: Page) => dialog(page).getByRole("region", { name: "After the change" });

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
  await expect(result(page)).toContainText("goes back to the card");
  await expect(result(page)).toContainText("Credit note for invoice F-77");
  await expectAccessible(page, "change items");
  await confirm(page).dblclick();
  await expect(dialog(page)).toHaveCount(0);
  expect(server.posts).toHaveLength(1);
  expect(server.posts[0]?.body.changes).toEqual({
    lines: [{ order_line_id: "o1-shirt", quantity: 1 }],
    add: [],
  });
  await expect(page.getByRole("main")).toContainText(kc(600));
});
