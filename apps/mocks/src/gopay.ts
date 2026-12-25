import { randomInt, randomUUID } from "node:crypto";
import type { Context, Hono } from "hono";

/**
 * GoPay Payments API v4 stand-in, shapes from https://api-docs.gopay.com (2026-12-25). Nothing
 * was compared with GoPay itself.
 */
const REFUSED_SECRET = "f".repeat(32);
const UNKNOWN_GOID = "8000000000";
const RIGHTS_A_CLIENT_LACKS: Record<string, string> = {
  "1000000403": "payment:",
  "1000000404": "event:",
};
const LIFETIME_S = 900;
const MAX_TOKENS = 1_000;
const MAX_PAYMENTS = 10_000;
const PAGE = process.env.GOPAY_PAGE_URL ?? "http://mocks.localhost:8080/gopay";
const MESSAGES_TO = process.env.GOPAY_MESSAGES_TO;
const HOUR = 3_600_000;
const LIVES = { untouched: HOUR, qr: 96 * HOUR, card: HOUR, bank: 168 * HOUR };
const tokens = new Map<string, { expires: number; client: string; scopes: string[] }>();

interface Refund {
  id: string;
  state: "REQUESTED" | "SUCCESS" | "FAILED";
  amount: number;
  currency: string;
  created_at: string;
  updated_at?: string;
}
interface Payment {
  client: string;
  asked: PaymentRequest;
  state: string;
  way: keyof typeof LIVES;
  since: number;
  /** A card payment can be returned in part only after the acquirer has processed it. */
  processed: boolean;
  refunds: Refund[];
}
interface PaymentRequest {
  amount: number;
  currency: string;
  order_number: string;
  customer: { email: string };
  callback: { return_url: string; notification_url?: string };
}
const payments = new Map<string, Payment>();

export function gopayRoutes(app: Hono) {
  app.post("/gopay/oauth2/token", async (c) => {
    const basic = Buffer.from((c.req.header("authorization") ?? "").slice(6), "base64").toString();
    const [client, secret] = basic.split(":");
    if (!client || !secret || secret.endsWith(REFUSED_SECRET)) return refused(c, 401);
    const form = new URLSearchParams(await c.req.text());
    const scopes = (form.get("scope") ?? "").split(" ").filter(Boolean);
    if (form.get("grant_type") !== "client_credentials" || !scopes.length) return refused(c, 400);
    const lacks = RIGHTS_A_CLIENT_LACKS[client];
    if (lacks && scopes.some((scope) => scope.startsWith(lacks))) return refused(c, 403);
    for (const [token, { expires }] of tokens) if (expires <= Date.now()) tokens.delete(token);
    if (tokens.size >= MAX_TOKENS) return refused(c, 500);
    const token = randomUUID();
    tokens.set(token, { expires: Date.now() + LIFETIME_S * 1000, client, scopes });
    return c.json({
      token_type: "bearer",
      access_token: token,
      scope: scopes.join(" "),
      expires_in: LIFETIME_S,
    });
  });
  app.get("/gopay/eshops/:goid/events", (c) => {
    const no = mayNot(c, "event:read");
    if (no) return refused(c, no);
    return c.req.param("goid") === UNKNOWN_GOID ? refused(c, 404) : c.json({ items: [] });
  });

  app.post("/gopay/eshops/:goid/payments", async (c) => {
    const no = mayNot(c, "payment:write");
    if (no) return refused(c, no);
    if (c.req.param("goid") === UNKNOWN_GOID) return refused(c, 404);
    const asked: unknown = await c.req.json().catch(() => null);
    const wrong = whatIsWrong(asked);
    if (wrong) return refused(c, 400, wrong);
    if (payments.size >= MAX_PAYMENTS) return refused(c, 500);
    const id = `3${randomInt(10 ** 9, 10 ** 10)}`;
    const client = clientOf(c) ?? "";
    payments.set(id, {
      client,
      asked: asked as PaymentRequest,
      state: "CREATED",
      way: "untouched",
      since: Date.now(),
      processed: false,
      refunds: [],
    });
    return c.json(details(id), 201);
  });
  app.get("/gopay/payments/:id", (c) => {
    const no = mayNot(c, "payment:read");
    if (no) return refused(c, no);
    return own(c) ? c.json(details(c.req.param("id"))) : refused(c, 404);
  });
  app.delete("/gopay/payments/:id", async (c) => {
    const no = mayNot(c, "payment:write");
    if (no) return refused(c, no);
    const payment = own(c);
    if (!payment) return refused(c, 404);
    if (stateOf(payment) !== "CREATED") return refused(c, 409);
    await becomes(c.req.param("id"), payment, "CANCELED");
    return c.body(null, 204);
  });

  app.get("/gopay/payments/:id/refunds", (c) => {
    const no = mayNot(c, "payment:read");
    if (no) return refused(c, no);
    const payment = own(c);
    return payment ? c.json(payment.refunds.toReversed()) : refused(c, 404);
  });
  app.post("/gopay/payments/:id/refunds", async (c) => {
    const no = mayNot(c, "payment:write");
    if (no) return refused(c, no);
    const payment = own(c);
    if (!payment) return refused(c, 404);
    const body: unknown = await c.req.json().catch(() => null);
    const amount = body && typeof body === "object" && "amount" in body ? body.amount : null;
    if (!Number.isInteger(amount) || Number(amount) < 1 || Object.keys(body ?? {}).length !== 1)
      return refused(c, 400, "amount must be a positive integer");
    if (!["PAID", "PARTIALLY_REFUNDED"].includes(payment.state)) return refused(c, 409);
    if (payment.refunds.some((refund) => refund.state === "REQUESTED")) return refused(c, 409);
    if (returned(payment) + Number(amount) > payment.asked.amount) return refused(c, 400);
    const byCard = payment.way === "card";
    if (byCard && !payment.processed && amount !== payment.asked.amount) return refused(c, 409);
    const refund: Refund = {
      id: `305${randomInt(10 ** 7, 10 ** 8)}`,
      state: byCard ? "REQUESTED" : "SUCCESS",
      amount: Number(amount),
      currency: payment.asked.currency,
      created_at: new Date().toISOString(),
    };
    payment.refunds.push(refund);
    if (!byCard) await afterRefund(c.req.param("id"), payment);
    return c.json(refund, 201);
  });

  app.get("/gopay/gw/:id", (c) => {
    const payment = payments.get(c.req.param("id"));
    if (!payment || !["CREATED", "PAYMENT_METHOD_CHOSEN"].includes(stateOf(payment)))
      return c.html("<h1>GoPay (test)</h1><p>Closed.</p>");
    const button = (does: string, label: string) =>
      `<button name="does" value="${does}">${label}</button> `;
    const { amount, currency } = payment.asked;
    return c.html(
      `<!doctype html><html lang="en"><title>GoPay (test)</title><h1>GoPay (test)</h1>
<p>${amount / 100} ${currency}</p>
<form method="post">${button("card", "Pay by card")}${button("decline", "Decline")}${button("quiet", "Pay, but send no message")}${button("bank", "Pay from a bank, the money comes later")}${button("qr", "Show a QR code")}${button("back", "Back to the shop")}</form></html>`,
    );
  });
  app.post("/gopay/gw/:id", async (c) => {
    const id = c.req.param("id");
    const payment = payments.get(id);
    if (!payment || !["CREATED", "PAYMENT_METHOD_CHOSEN"].includes(stateOf(payment)))
      return c.html("<h1>GoPay (test)</h1><p>Closed.</p>");
    const does = new URLSearchParams(await c.req.text()).get("does");
    if (does === "card" || does === "quiet") payment.way = "card";
    if (does === "card") await becomes(id, payment, "PAID");
    if (does === "quiet") payment.state = "PAID";
    if (does === "decline") await becomes(id, payment, "CANCELED");
    if (does === "bank")
      Object.assign(payment, { way: "bank", state: "PAYMENT_METHOD_CHOSEN", since: Date.now() });
    if (does === "qr") payment.way = "qr";
    return c.redirect(withId(payment.asked.callback.return_url, id), 303);
  });

  /** What only GoPay, a bank or the merchant in their GoPay account can do. For tests. */
  app.post("/gopay/_payments/:id/:does", async (c) => {
    const { id, does } = c.req.param();
    const payment = payments.get(id);
    if (!payment) return c.notFound();
    const open = payment.refunds.find((refund) => refund.state === "REQUESTED");
    if (does === "arrives") await becomes(id, payment, "PAID");
    else if (does === "processed") payment.processed = true;
    else if (does === "refund-succeeds" && open) {
      Object.assign(open, { state: "SUCCESS", updated_at: new Date().toISOString() });
      await afterRefund(id, payment);
    } else if (does === "refund-fails" && open)
      Object.assign(open, { state: "FAILED", updated_at: new Date().toISOString() });
    else return c.notFound();
    return c.json({ state: payment.state, refunds: payment.refunds });
  });
}

const FIELDS = ["amount", "currency", "order_number", "order_description", "customer", "callback"];
const CURRENCIES = ["CZK", "EUR", "PLN", "USD", "GBP", "HUF", "RON"];

function whatIsWrong(asked: unknown): string | undefined {
  const { amount, currency, order_number, customer, callback, ...rest } = (asked ??
    {}) as Partial<PaymentRequest>;
  const unknown = Object.keys(rest).find((field) => !FIELDS.includes(field));
  if (unknown) return `Unknown field: ${unknown}`;
  if (!Number.isInteger(amount) || Number(amount) < 0) return "amount must be a positive integer";
  if (!CURRENCIES.includes(currency ?? "")) return "currency";
  if (!/^[a-z0-9]{1,128}$/i.test(order_number ?? "")) return "order_number";
  if (!customer?.email?.includes("@") || customer.email.length > 128) return "customer.email";
  if (!URL.canParse(callback?.return_url ?? "") || callback?.return_url.includes("#"))
    return "callback.return_url";
  return undefined;
}

function stateOf(payment: Payment): string {
  const open = ["CREATED", "PAYMENT_METHOD_CHOSEN"].includes(payment.state);
  return open && Date.now() - payment.since >= LIVES[payment.way] ? "TIMEOUTED" : payment.state;
}

function details(id: string) {
  const { asked, ...payment } = payments.get(id) as Payment;
  const { amount, currency, order_number, customer } = asked;
  const state = stateOf({ asked, ...payment });
  const payment_secret = `ps_${"0".repeat(32)}`;
  const gw_url = `${PAGE}/gw/${id}`;
  return { id, order_number, state, amount, currency, customer, gw_url, payment_secret };
}

const returned = ({ refunds }: Payment) =>
  refunds.reduce((sum, { state, amount }) => sum + (state === "FAILED" ? 0 : amount), 0);

const afterRefund = (id: string, payment: Payment) =>
  becomes(
    id,
    payment,
    returned(payment) === payment.asked.amount ? "REFUNDED" : "PARTIALLY_REFUNDED",
  );

async function becomes(id: string, payment: Payment, state: string) {
  payment.state = state;
  const to = payment.asked.callback.notification_url;
  if (!to || !URL.canParse(to)) return;
  const { pathname, search, origin } = new URL(withId(to, id));
  await fetch((MESSAGES_TO ?? origin) + pathname + search).catch((error) =>
    console.warn("GoPay stand-in: message not delivered", error),
  );
}

function withId(address: string, id: string) {
  const to = new URL(address);
  to.searchParams.set("id", id);
  return to.toString();
}

const clientOf = (c: Context) =>
  tokens.get((c.req.header("authorization") ?? "").replace("Bearer ", ""))?.client;

function own(c: Context) {
  const payment = payments.get(c.req.param("id") ?? "");
  return payment?.client === clientOf(c) ? payment : undefined;
}

function mayNot(c: Context, scope: string): 401 | 403 | undefined {
  const token = tokens.get((c.req.header("authorization") ?? "").replace("Bearer ", ""));
  if (!token || token.expires <= Date.now()) return 401;
  return token.scopes.includes(scope) ? undefined : 403;
}

const WORDS = {
  400: ["BAD_REQUEST", "Invalid request parameter"],
  401: ["UNAUTHORIZED", "Unauthorized"],
  403: ["FORBIDDEN", "Forbidden"],
  404: ["NOT_FOUND", "Not found"],
  409: ["CONFLICT", "Conflict"],
  500: ["INTERNAL_SERVER_ERROR", "Internal server error"],
} as const;

function refused(c: Context, code: keyof typeof WORDS, detail?: string) {
  const [error, message] = WORDS[code];
  const path = c.req.path.replace("/gopay", "");
  const timestamp = new Date().toISOString();
  return c.json({ code, error, message, ...(detail && { detail }), path, timestamp }, code);
}
