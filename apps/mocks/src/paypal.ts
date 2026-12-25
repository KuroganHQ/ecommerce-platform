import { randomBytes, randomUUID } from "node:crypto";
import type { Context, Hono } from "hono";

/**
 * PayPal REST stand-in for tokens, webhooks and orders. It answers as PayPal's sandbox did on
 * 2026-12-25, but also takes http addresses, because the API of a local stack has no other.
 */
const REFUSED_SECRET = "f".repeat(32);
const FULL_APP = "full-app";
const ROOM = 10;
const LIFETIME_S = 32_400;
const MAX_TOKENS = 1_000;
const MAX_APPS = 1_000;
const MAX_ORDERS = 10_000;
const PAGE = process.env.PAYPAL_PAGE_URL ?? "http://mocks.localhost:8080/paypal";
const PAYER = "TESTBUYER0001";
const CAPTURED = { pay: "COMPLETED", close: "COMPLETED", hold: "PENDING", decline: "" } as const;

interface Hook {
  id: string;
  url: string;
  event_types: unknown;
}
const tokens = new Map<string, { expires: number; client: string; weak: boolean }>();
const apps = new Map<string, Hook[]>();

interface Money {
  currency_code: string;
  value: string;
}
interface Capture {
  id: string;
  status: string;
  amount: Money;
}
interface Refund extends Capture {
  custom_id?: string;
  links: { rel: string; href: string }[];
}
interface Order {
  id: string;
  intent: string;
  status: string;
  purchase_units: {
    amount: Money;
    payments?: { captures: Capture[]; refunds?: Refund[] };
  }[];
  links: { rel: string; href: string }[];
}
interface Kept {
  client: string;
  request: string;
  back: string;
  left: string;
  captured: string;
  refunds: string;
  refunded: Map<string, Refund>;
  order: Order;
}
const orders = new Map<string, Kept>();

const newId = () => randomBytes(9).toString("hex").slice(0, 17).toUpperCase();
const refuse = (c: Context, status: 400 | 401 | 403 | 404 | 503, name: string) =>
  c.json({ name, message: name, details: [], links: [] }, status);
const refuseOrder = (c: Context, issue: string) =>
  c.json({ name: "UNPROCESSABLE_ENTITY", details: [{ issue }] }, 422);

function hooksOf(client: string): Hook[] {
  const known = apps.get(client);
  if (known) return known;
  const taken = client === FULL_APP ? ROOM : 0;
  const hooks = Array.from({ length: taken }, (_, n) => ({
    id: newId(),
    url: `https://elsewhere.example/${n}`,
    event_types: [],
  }));
  if (apps.size < MAX_APPS) apps.set(client, hooks);
  return hooks;
}

/** The caller's app, or the refusal. */
function clientOf(c: Context): string | Response {
  const bearer = /^Bearer (\S+)$/i.exec(c.req.header("authorization") ?? "")?.[1];
  const known = tokens.get(bearer ?? "");
  if (!known || known.expires <= Date.now()) return refuse(c, 401, "AUTHENTICATION_FAILURE");
  return known.weak ? refuse(c, 403, "NOT_AUTHORIZED") : known.client;
}

function open(c: Context): Hook[] | Response {
  const client = clientOf(c);
  return client instanceof Response ? client : hooksOf(client);
}

function ownOrder(c: Context): Kept | Response {
  const client = clientOf(c);
  if (client instanceof Response) return client;
  const kept = orders.get(c.req.param("id") ?? "");
  return kept?.client === client ? kept : refuse(c, 404, "RESOURCE_NOT_FOUND");
}

const cents = ({ value }: Money) => Math.round(Number(value) * 100);

/** The refund, or why it is not possible. The message about one names only the capture. */
async function giveBack(kept: Kept, amount: Money, custom_id?: string): Promise<Refund | string> {
  const payments = kept.order.purchase_units[0]?.payments;
  const capture = payments?.captures[0];
  if (!payments || !capture) return "PENDING_CAPTURE";
  payments.refunds ??= [];
  const left = cents(capture.amount) - payments.refunds.reduce((n, r) => n + cents(r.amount), 0);
  if (left === 0) return "CAPTURE_FULLY_REFUNDED";
  if (amount.currency_code !== capture.amount.currency_code)
    return "REFUND_CAPTURE_CURRENCY_MISMATCH";
  if (cents(amount) > left) return "REFUND_AMOUNT_EXCEEDED";
  if (kept.refunds && kept.refunds !== "PENDING") return kept.refunds;
  const up = `https://api.paypal.test/v2/payments/captures/${capture.id}`;
  const refund: Refund = {
    id: newId(),
    status: kept.refunds || "COMPLETED",
    amount,
    ...(custom_id ? { custom_id } : {}),
    links: [{ rel: "up", href: up }],
  };
  payments.refunds.push(refund);
  capture.status = cents(amount) === left ? "REFUNDED" : "PARTIALLY_REFUNDED";
  await tell(kept, "PAYMENT.CAPTURE.REFUNDED", refund);
  return refund;
}

async function tell(
  { client, order }: Kept,
  event_type = "CHECKOUT.ORDER.APPROVED",
  refund?: Refund,
) {
  const capture = order.purchase_units[0]?.payments?.captures[0];
  const about = { ...capture, supplementary_data: { related_ids: { order_id: order.id } } };
  const resource = refund ?? (capture ? about : order);
  const body = JSON.stringify({ id: `WH-${newId()}`, event_type, resource });
  for (const { url } of apps.get(client) ?? [])
    await fetch(url, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body,
    }).catch(() => console.warn("PayPal stand-in: message not delivered"));
}

export function paypalRoutes(app: Hono) {
  app.post("/paypal/v1/oauth2/token", async (c) => {
    const basic = /^Basic (\S+)$/i.exec(c.req.header("authorization") ?? "")?.[1] ?? "";
    const [client = "", secret = ""] = Buffer.from(basic, "base64").toString().split(":");
    const form = new URLSearchParams(await c.req.text());
    if (form.get("grant_type") !== "client_credentials")
      return c.json({ error: "unsupported_grant_type" }, 400);
    if (!client || secret === REFUSED_SECRET)
      return c.json(
        { error: "invalid_client", error_description: "Client Authentication failed" },
        401,
      );
    for (const [token, { expires }] of tokens) if (expires <= Date.now()) tokens.delete(token);
    if (tokens.size >= MAX_TOKENS) return c.json({ error: "token storage full" }, 507);
    const token = randomUUID();
    tokens.set(token, { expires: Date.now() + LIFETIME_S * 1000, client, weak: !secret });
    return c.json({ access_token: token, token_type: "Bearer", expires_in: LIFETIME_S });
  });

  app.get("/paypal/v1/notifications/webhooks", (c) => {
    const hooks = open(c);
    return hooks instanceof Response ? hooks : c.json({ webhooks: hooks });
  });

  app.post("/paypal/v1/notifications/webhooks", async (c) => {
    const hooks = open(c);
    if (hooks instanceof Response) return hooks;
    const { url, event_types } = await c.req.json().catch(() => ({}));
    if (typeof url !== "string" || !URL.canParse(url) || !Array.isArray(event_types))
      return refuse(c, 400, "VALIDATION_ERROR");
    if (hooks.some((h) => h.url === url)) return refuse(c, 400, "WEBHOOK_URL_ALREADY_EXISTS");
    if (hooks.length >= ROOM) return refuse(c, 400, "WEBHOOK_NUMBER_LIMIT_EXCEEDED");
    const hook = { id: newId(), url, event_types };
    hooks.push(hook);
    return c.json(hook, 201);
  });

  app.delete("/paypal/v1/notifications/webhooks/:id", (c) => {
    const hooks = open(c);
    if (hooks instanceof Response) return hooks;
    const at = hooks.findIndex((h) => h.id === c.req.param("id"));
    if (at < 0) return refuse(c, 404, "INVALID_RESOURCE_ID");
    hooks.splice(at, 1);
    return c.body(null, 204);
  });

  app.post("/paypal/v2/checkout/orders", async (c) => {
    const client = clientOf(c);
    if (client instanceof Response) return client;
    const request = c.req.header("paypal-request-id") ?? "";
    const known = [...orders.values()].find((o) => o.client === client && o.request === request);
    if (known && request) return c.json(known.order, 200);
    const { purchase_units, payment_source } = await c.req.json().catch(() => ({}));
    const how = payment_source?.paypal?.experience_context ?? {};
    const amount = purchase_units?.[0]?.amount ?? {};
    if (!/^\d+\.\d\d$/.test(amount.value) || Number(amount.value) <= 0)
      return refuseOrder(c, "INVALID_PARAMETER_VALUE");
    if (!["CZK", "DKK", "EUR", "PLN", "SEK"].includes(amount.currency_code))
      return refuseOrder(c, "CURRENCY_NOT_SUPPORTED");
    if (!URL.canParse(how.return_url) || !URL.canParse(how.cancel_url))
      return refuse(c, 400, "INVALID_REQUEST");
    if (orders.size >= MAX_ORDERS) return refuse(c, 503, "SERVICE_UNAVAILABLE");
    const id = newId();
    const order = {
      id,
      intent: "CAPTURE",
      status: "PAYER_ACTION_REQUIRED",
      purchase_units,
      links: [{ rel: "payer-action", href: `${PAGE}/checkoutnow?token=${id}` }],
    };
    const { return_url: back, cancel_url: left } = how;
    const kept = { client, request, back, left, captured: "", refunds: "", refunded: new Map() };
    orders.set(id, { ...kept, order });
    return c.json(order, 201);
  });
  app.get("/paypal/v2/checkout/orders/:id", (c) => {
    const kept = ownOrder(c);
    return kept instanceof Response ? kept : c.json(kept.order);
  });
  app.post("/paypal/v2/checkout/orders/:id/capture", (c) => {
    const kept = ownOrder(c);
    if (kept instanceof Response) return kept;
    const { order, captured: status } = kept;
    const [unit] = order.purchase_units;
    if (order.status === "COMPLETED") return refuseOrder(c, "ORDER_ALREADY_CAPTURED");
    if (order.status !== "APPROVED" || !unit) return refuseOrder(c, "ORDER_NOT_APPROVED");
    if (!status) return refuseOrder(c, "INSTRUMENT_DECLINED");
    order.status = "COMPLETED";
    unit.payments = { captures: [{ id: newId(), status, amount: unit.amount }] };
    return c.json(order, 201);
  });

  app.post("/paypal/v2/payments/captures/:id/refund", async (c) => {
    const client = clientOf(c);
    if (client instanceof Response) return client;
    const kept = [...orders.values()].find(
      ({ client: owner, order }) =>
        owner === client &&
        order.purchase_units[0]?.payments?.captures[0]?.id === c.req.param("id"),
    );
    if (!kept) return refuse(c, 404, "RESOURCE_NOT_FOUND");
    const request = c.req.header("paypal-request-id") ?? "";
    const known = kept.refunded.get(request);
    if (known && request) return c.json(known, 200);
    const { amount, custom_id } = await c.req.json().catch(() => ({}));
    const refund = await giveBack(kept, amount, custom_id);
    if (typeof refund === "string") return refuseOrder(c, refund);
    kept.refunded.set(request, refund);
    return c.json(refund, 201);
  });

  /**
   * Tests only: the customer agrees and nobody tells the shop, a held payment ends, the next
   * refunds are refused or stay `PENDING`, somebody refunds in PayPal itself.
   */
  app.post("/paypal/_orders/:id", async (c) => {
    const kept = orders.get(c.req.param("id"));
    if (!kept) return c.notFound();
    const { agrees, ends, refunds, refunded_there } = (await c.req.json()) as Record<
      string,
      string | undefined
    >;
    const capture = kept.order.purchase_units[0]?.payments?.captures[0];
    if (agrees && Object.hasOwn(CAPTURED, agrees)) {
      kept.order.status = "APPROVED";
      kept.captured = CAPTURED[agrees as keyof typeof CAPTURED];
    }
    if (ends && capture) {
      capture.status = ends;
      await tell(kept, `PAYMENT.CAPTURE.${ends}`);
    }
    if (refunds !== undefined) kept.refunds = refunds;
    if (refunded_there && capture)
      await giveBack(kept, { ...capture.amount, value: refunded_there });
    return c.json(kept.order);
  });

  app.get("/paypal/checkoutnow", (c) => {
    const order = orders.get(c.req.query("token") ?? "")?.order;
    if (order?.status !== "PAYER_ACTION_REQUIRED")
      return c.html("<h1>PayPal (test)</h1><p>Closed.</p>");
    const button = (does: string, label: string) =>
      `<button name="does" value="${does}">${label}</button> `;
    const { value, currency_code } = order.purchase_units[0]?.amount ?? {};
    return c.html(
      `<!doctype html><html lang="en"><title>PayPal (test)</title><h1>PayPal (test)</h1><p>${value} ${currency_code}</p>
<form method="post">${button("pay", "Pay")}${button("close", "Pay and close the page")}${button("decline", "Pay with a card that is refused")}${button("hold", "Pay, PayPal holds the money")}${button("leave", "Back to the shop")}</form></html>`,
    );
  });
  app.post("/paypal/checkoutnow", async (c) => {
    const kept = orders.get(c.req.query("token") ?? "");
    if (kept?.order.status !== "PAYER_ACTION_REQUIRED") return c.notFound();
    const does = new URLSearchParams(await c.req.text()).get("does") ?? "";
    const { id } = kept.order;
    if (!Object.hasOwn(CAPTURED, does)) {
      const left = new URL(kept.left);
      left.searchParams.set("token", id);
      return c.redirect(left.href, 303);
    }
    kept.order.status = "APPROVED";
    kept.captured = CAPTURED[does as keyof typeof CAPTURED];
    if (does === "close") {
      await tell(kept);
      return c.html("<h1>PayPal (test)</h1><p>You agreed. The shop was told.</p>");
    }
    const back = new URL(kept.back);
    back.searchParams.set("token", id);
    back.searchParams.set("PayerID", PAYER);
    return c.redirect(back.href, 303);
  });
}
