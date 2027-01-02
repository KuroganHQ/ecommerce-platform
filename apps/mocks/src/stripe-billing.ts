import { createHmac, randomUUID } from "node:crypto";
import type { Context, Hono } from "hono";

/**
 * Stripe stand-in for the plans of the shops: products, prices, Checkout in subscription mode and
 * the customer portal, shapes from https://docs.stripe.com/api (2027-01-02). stripe-mock answers
 * every question with the same data, so nobody can buy a plan from it. Nothing was compared with
 * Stripe itself.
 */
const PAGE = process.env.STRIPE_BILLING_PAGE_URL ?? "http://mocks.localhost:8080/stripe-billing";
const EVENTS_TO = process.env.STRIPE_BILLING_EVENTS_TO;
const SECRET = process.env.STRIPE_BILLING_WEBHOOK_SECRET ?? "whsec_local_billing_0123456789";
const MAX = 10_000;
const DAY_S = 86_400;

interface Price {
  id: string;
  active: boolean;
  lookup_key: string | null;
  product: string;
  unit_amount: number;
  currency: string;
  recurring: { interval: string };
  tax_behavior: string;
  metadata: Record<string, string>;
}
interface Subscription {
  id: string;
  customer: string;
  status: string;
  ended_at: number | null;
  cancel_at_period_end: boolean;
  items: { data: { price: Price; current_period_end: number }[] };
}
interface Session {
  id: string;
  status: "open" | "complete" | "expired";
  customer: string;
  subscription: string | null;
  url: string;
  asked: Record<string, string>;
}
interface Portal {
  id: string;
  metadata: Record<string, string>;
  prices: string[];
}

const products = new Map<string, { id: string; name: string; active: boolean }>();
const prices = new Map<string, Price>();
const portals = new Map<string, Portal>();
const visits = new Map<string, { customer: string; portal: string; back: string }>();
const sessions = new Map<string, Session>();
const subscriptions = new Map<string, Subscription>();

const now = () => Math.floor(Date.now() / 1000);
const newId = (kind: string) => `${kind}_${randomUUID().replaceAll("-", "")}`;
const missing = (c: Context) => c.json({ error: { code: "resource_missing" } }, 404);
const refused = (c: Context, code: string) => c.json({ error: { code } }, 400);
const form = async (c: Context) => new URLSearchParams(await c.req.text());
const closed = (c: Context) => c.html("<h1>Stripe (test)</h1><p>Closed.</p>");

function page(c: Context, title: string, lines: string[], buttons: [string, string][]) {
  const safe = (s: string) => s.replace(/[&<>"]/g, (x) => `&#${x.charCodeAt(0)};`);
  const shown = buttons.map(
    ([does, label]) => `<button name="does" value="${safe(does)}">${safe(label)}</button> `,
  );
  return c.html(
    `<!doctype html><html lang="en"><title>Stripe (test)</title><h1>${safe(title)}</h1>
${lines.map((l) => `<p>${safe(l)}</p>`).join("")}
<form method="post">${shown.join("")}</form></html>`,
  );
}

const money = (p: Price) =>
  `${p.unit_amount / 100} ${p.currency.toUpperCase()} a ${p.recurring.interval}`;
const offer = (p: Price) => `${products.get(p.product)?.name}, ${money(p)}`;

export function stripeBillingRoutes(app: Hono) {
  const api = "/stripe-billing/v1";

  app.get(`${api}/products/:id`, (c) => {
    const product = products.get(c.req.param("id"));
    return product ? c.json(product) : missing(c);
  });
  app.post(`${api}/products`, async (c) => {
    const f = await form(c);
    const product = { id: f.get("id") ?? newId("prod"), name: f.get("name") ?? "", active: true };
    products.set(product.id, product);
    return c.json(product);
  });
  app.post(`${api}/products/:id`, async (c) => {
    const product = products.get(c.req.param("id"));
    if (!product) return missing(c);
    product.name = (await form(c)).get("name") ?? product.name;
    return c.json(product);
  });

  app.get(`${api}/prices`, (c) => {
    const key = c.req.query("lookup_keys[]");
    return c.json({ data: [...prices.values()].filter((p) => p.active && p.lookup_key === key) });
  });
  app.post(`${api}/prices`, async (c) => {
    const f = await form(c);
    const key = f.get("lookup_key");
    const holder = [...prices.values()].find((p) => p.lookup_key === key);
    if (holder && f.get("transfer_lookup_key") !== "true") return refused(c, "lookup_key_taken");
    if (holder) holder.lookup_key = null;
    const price: Price = {
      id: newId("price"),
      active: true,
      lookup_key: key,
      product: f.get("product") ?? "",
      unit_amount: Number(f.get("unit_amount")),
      currency: f.get("currency") ?? "",
      recurring: { interval: f.get("recurring[interval]") ?? "" },
      tax_behavior: f.get("tax_behavior") ?? "unspecified",
      metadata: { plan: f.get("metadata[plan]") ?? "" },
    };
    prices.set(price.id, price);
    return c.json(price);
  });
  app.post(`${api}/prices/:id`, async (c) => {
    const price = prices.get(c.req.param("id"));
    if (!price) return missing(c);
    price.active = (await form(c)).get("active") !== "false";
    return c.json(price);
  });

  app.get(`${api}/billing_portal/configurations`, (c) => c.json({ data: [...portals.values()] }));
  const configure = async (c: Context) => {
    const f = await form(c);
    const id = c.req.param("id") ?? newId("bpc");
    const offered = [...f]
      .filter(([name]) => name.endsWith("[prices][]"))
      .map(([, price]) => price);
    const metadata = { commerce_plans: f.get("metadata[commerce_plans]") ?? "" };
    portals.set(id, { id, metadata, prices: offered });
    return c.json(portals.get(id));
  };
  app.post(`${api}/billing_portal/configurations`, configure);
  app.post(`${api}/billing_portal/configurations/:id`, configure);

  app.post(`${api}/customers`, (c) => c.json({ id: newId("cus") }));
  app.get(`${api}/subscriptions/:id`, (c) => {
    const subscription = subscriptions.get(c.req.param("id"));
    return subscription ? c.json(subscription) : missing(c);
  });

  app.post(`${api}/checkout/sessions`, async (c) => {
    const asked = Object.fromEntries(await form(c));
    const end = asked["subscription_data[trial_end]"];
    if (!prices.get(asked["line_items[0][price]"] ?? "")) return refused(c, "resource_missing");
    if (end && Number(end) < now() + 2 * DAY_S) return refused(c, "trial_end_too_soon");
    if (sessions.size >= MAX) return refused(c, "too_many");
    const id = newId("cs_test");
    const url = `${PAGE}/pay/${id}`;
    const customer = asked.customer ?? "";
    sessions.set(id, { id, status: "open", customer, subscription: null, url, asked });
    return c.json(sessions.get(id));
  });
  app.get(`${api}/checkout/sessions/:id`, (c) => {
    const session = sessions.get(c.req.param("id"));
    return session ? c.json(session) : missing(c);
  });
  app.post(`${api}/checkout/sessions/:id/expire`, (c) => {
    const session = sessions.get(c.req.param("id"));
    if (session?.status !== "open") return refused(c, "session_not_open");
    session.status = "expired";
    return c.json(session);
  });

  app.get("/stripe-billing/pay/:id", (c) => {
    const session = sessions.get(c.req.param("id"));
    const price = prices.get(session?.asked["line_items[0][price]"] ?? "");
    if (session?.status !== "open" || !price) return closed(c);
    const end = trialEnd(session.asked);
    const first = end ? `First payment ${new Date(end * 1000).toISOString().slice(0, 10)}` : "";
    return page(
      c,
      "Stripe (test)",
      [offer(price), first || "First payment today"],
      [
        ["pay", "Pay"],
        ["quiet", "Pay, but the message gets lost"],
        ["back", "Back"],
      ],
    );
  });
  app.post("/stripe-billing/pay/:id", async (c) => {
    const session = sessions.get(c.req.param("id"));
    const price = prices.get(session?.asked["line_items[0][price]"] ?? "");
    if (session?.status !== "open" || !price) return closed(c);
    const does = (await form(c)).get("does");
    if (does === "back") return c.redirect(session.asked.cancel_url ?? "", 303);
    const end = trialEnd(session.asked);
    const subscription: Subscription = {
      id: newId("sub"),
      customer: session.customer,
      status: end ? "trialing" : "active",
      ended_at: null,
      cancel_at_period_end: false,
      items: { data: [{ price, current_period_end: end ?? periodEnd(price) }] },
    };
    subscriptions.set(subscription.id, subscription);
    Object.assign(session, { status: "complete", subscription: subscription.id });
    if (does !== "quiet") await tell("checkout.session.completed", session);
    return c.redirect(session.asked.success_url ?? "", 303);
  });

  app.post(`${api}/billing_portal/sessions`, async (c) => {
    const f = await form(c);
    const id = newId("bps");
    visits.set(id, {
      customer: f.get("customer") ?? "",
      portal: f.get("configuration") ?? "",
      back: f.get("return_url") ?? "",
    });
    return c.json({ id, url: `${PAGE}/portal/${id}` });
  });
  app.get("/stripe-billing/portal/:id", (c) => {
    const visit = visits.get(c.req.param("id"));
    const own = visit && latest(visit.customer);
    if (!own) return closed(c);
    const offered = portals.get(visit.portal)?.prices.flatMap((id) => prices.get(id) ?? []) ?? [];
    const item = own.items.data[0];
    return page(
      c,
      "Stripe (test), your subscription",
      [item ? offer(item.price) : "", own.status],
      [
        ...offered.map((p): [string, string] => [p.id, `Change to ${offer(p)}`]),
        ["cancel", "Cancel at the end of the period"],
        ["end", "Let the period end now"],
        ["past_due", "Let a payment fail"],
        ["unpaid", "Stop trying the card"],
        ["active", "Pay what is open"],
        ["back", "Back"],
      ],
    );
  });
  app.post("/stripe-billing/portal/:id", async (c) => {
    const visit = visits.get(c.req.param("id"));
    const own = visit && latest(visit.customer);
    if (!own) return closed(c);
    const does = (await form(c)).get("does") ?? "";
    const price = prices.get(does);
    const item = own.items.data[0];
    if (price && item) item.price = price;
    if (does === "cancel") own.cancel_at_period_end = true;
    if (does === "end") Object.assign(own, { status: "canceled", ended_at: now() });
    if (["past_due", "unpaid", "active"].includes(does)) own.status = does;
    if (does !== "back")
      await tell(`customer.subscription.${does === "end" ? "deleted" : "updated"}`, own);
    return c.redirect(visit.back, 303);
  });
}

const periodEnd = (price: Price) =>
  now() + (price.recurring.interval === "year" ? 365 : 30) * DAY_S;

function trialEnd(asked: Record<string, string>): number | undefined {
  const end = asked["subscription_data[trial_end]"];
  const days = asked["subscription_data[trial_period_days]"];
  if (end) return Number(end);
  return days ? now() + Number(days) * DAY_S : undefined;
}

const latest = (customer: string) =>
  [...subscriptions.values()].findLast((s) => s.customer === customer);

async function tell(type: string, object: unknown) {
  if (!EVENTS_TO) return;
  const body = JSON.stringify({ id: newId("evt"), type, livemode: false, data: { object } });
  const t = now();
  const v1 = createHmac("sha256", SECRET).update(`${t}.${body}`).digest("hex");
  const headers = { "content-type": "application/json", "stripe-signature": `t=${t},v1=${v1}` };
  await fetch(EVENTS_TO, { method: "POST", headers, body }).catch((error) =>
    console.warn("Stripe stand-in: event not delivered", error),
  );
}
