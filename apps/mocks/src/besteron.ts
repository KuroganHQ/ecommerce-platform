import { randomUUID } from "node:crypto";
import type { Context, Hono } from "hono";

/**
 * Stand-in for Besteron's payment gateway, written from https://docs.besteron.com as of
 * 2026-12-25. Nothing in it was compared with Besteron itself.
 */
const KEYS = { gate: "demo-payment-key", passive: "demo-api-key" };
type Service = keyof typeof KEYS;
interface Payment {
  owner: string;
  intent: Record<string, unknown>;
  createdAt: number;
  status: string;
  method: string | null;
}

const PAGE = process.env.BESTERON_PAGE_URL ?? "http://mocks.localhost:8080/besteron";
const MESSAGES_TO = process.env.BESTERON_MESSAGES_TO;
const TOKEN_S = 600;
const MAX_KEPT = 1_000;
const GUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;
const tokens = new Map<string, { service: Service; client: string; expires: number }>();
const payments = new Map<string, Payment>();

const record = (value: unknown): Record<string, unknown> =>
  typeof value === "object" && value !== null ? (value as Record<string, unknown>) : {};

function keep<T>(kept: Map<string, T>, value: T) {
  const oldest = kept.keys().next().value;
  if (kept.size >= MAX_KEPT && oldest !== undefined) kept.delete(oldest);
  const id = randomUUID();
  kept.set(id, value);
  return id;
}

function clientOf(c: Context, service: Service) {
  const bearer = /^Bearer (\S+)$/i.exec(c.req.header("authorization") ?? "")?.[1] ?? "";
  const known = tokens.get(bearer);
  return known?.service === service && known.expires > Date.now() ? known.client : undefined;
}

function invalid(intent: Record<string, unknown>) {
  const { returnUrl } = record(intent.callback);
  const between = (value: unknown, max: number) =>
    Number.isInteger(value) && Number(value) >= 1 && Number(value) <= max;
  const listed = (value: unknown) => Array.isArray(value) && value.length > 0;
  return (
    intent.transactionType !== "SALE" ||
    !between(intent.totalAmount, 99_999_999_999_100) ||
    !["EUR", "CZK", "HUF", "PLN", "RON"].includes(String(intent.currencyCode)) ||
    !/^[A-Za-z0-9]{1,128}$/.test(String(intent.orderNumber ?? "")) ||
    !/^[A-Z]{2}$/.test(String(intent.language ?? "")) ||
    !listed(intent.paymentMethods) ||
    !listed(intent.items) ||
    !record(intent.buyer).email ||
    !URL.canParse(String(returnUrl)) ||
    !between(intent.validityTime ?? 3_600, 2_592_000)
  );
}

function statusOf({ status, createdAt, intent }: Payment) {
  const ends = createdAt + Number(intent.validityTime ?? 3_600) * 1_000;
  return status === "Created" && Date.now() >= ends ? "Timeouted" : status;
}

const withId = (url: unknown, id: string) => {
  const to = new URL(String(url));
  to.searchParams.set("transactionId", id);
  return to.toString();
};

export function besteronRoutes(app: Hono) {
  app.post("/besteron/:service{gate|passive}/api/v1/oauth2/token", async (c) => {
    const service = c.req.param("service") as Service;
    const form = new URLSearchParams(await c.req.text());
    const client = form.get("client_id") ?? "";
    if (
      !c.req.header("content-type")?.startsWith("application/x-www-form-urlencoded") ||
      form.get("grant_type") !== "client_credentials" ||
      !/^\d{1,20}$/.test(client) ||
      form.get("client_secret") !== KEYS[service]
    )
      return c.json({ title: "Unauthorized", status: 401 }, 401);
    const access_token = keep(tokens, { service, client, expires: Date.now() + TOKEN_S * 1_000 });
    return c.json({ token_type: "bearer", access_token, expires_in: TOKEN_S });
  });

  app.post("/besteron/gate/api/v1/payment-intents", async (c) => {
    const owner = clientOf(c, "gate");
    if (!owner) return c.body(null, 401);
    const intent = record(await c.req.json().catch(() => null));
    if (invalid(intent)) {
      const errorMessage = "Invalid request.";
      const error = { errorCode: "PAYMENT_INTENT_ERROR", errorMessage, errorType: "validation" };
      return c.json({ data: null, errors: [{ ...error, field: null }] }, 400);
    }
    const payment = { owner, intent, createdAt: Date.now(), status: "Created", method: null };
    const transactionId = keep(payments, payment);
    const redirectUrl = `${PAGE}/widget?sh=${transactionId}`;
    return c.json({ data: { transactionId, securityHash: transactionId, redirectUrl } });
  });

  app.post("/besteron/passive/api/v1/payment-intents/:id", (c) => {
    const client = clientOf(c, "passive");
    if (!client) return c.body(null, 401);
    const id = c.req.param("id");
    if (!GUID.test(id)) return c.json({ title: "Bad Request", status: 400 }, 400);
    const payment = payments.get(id);
    if (payment?.owner !== client) return c.body(null, 204);
    return c.json({
      transaction: {
        transactionId: id,
        createdAt: new Date(payment.createdAt).toISOString(),
        status: statusOf(payment),
        selectedPaymentMethod: payment.method,
        paymentIntent: payment.intent,
      },
    });
  });

  app.get("/besteron/widget", (c) => {
    const payment = payments.get(c.req.query("sh") ?? "");
    if (!payment || !["Created", "WaitingForConfirmation"].includes(statusOf(payment)))
      return c.html("<h1>Besteron (test)</h1><p>Closed.</p>");
    const { totalAmount, currencyCode, paymentMethods } = payment.intent;
    const methods = (paymentMethods as string[])
      .filter((method) => /^[A-Z0-9]{1,64}$/.test(method))
      .map((method) => `<option>${method}</option>`);
    const button = (does: string, label: string) =>
      `<button name="does" value="${does}">${label}</button> `;
    return c.html(
      `<!doctype html><html lang="en"><title>Besteron (test)</title><h1>Besteron (test)</h1>
<p>${Number(totalAmount) / 100} ${String(currencyCode)}</p>
<form method="post"><label>Method <select name="method">${methods.join("")}</select></label>
${button("pay", "Pay")}${button("decline", "Decline")}${button("quiet", "Pay, but send no message")}${button("bank", "Go to the bank")}${button("back", "Back to the shop")}</form></html>`,
    );
  });
  app.post("/besteron/widget", async (c) => {
    const id = c.req.query("sh") ?? "";
    const payment = payments.get(id);
    if (!payment || !["Created", "WaitingForConfirmation"].includes(statusOf(payment)))
      return c.html("<h1>Besteron (test)</h1><p>Closed.</p>");
    const form = new URLSearchParams(await c.req.text());
    const does = form.get("does");
    if (does !== "back") {
      payment.method = form.get("method");
      const ends = { decline: "Canceled", bank: "WaitingForConfirmation" };
      payment.status = ends[does as keyof typeof ends] ?? "Completed";
      if (does !== "quiet") await notify(payment, id);
    }
    if (does === "bank") return c.redirect(`${PAGE}/widget?sh=${id}`, 303);
    return c.redirect(withId(record(payment.intent.callback).returnUrl, id), 303);
  });
}

async function notify({ intent }: Payment, id: string) {
  const { notificationUrl } = record(intent.callback);
  if (!URL.canParse(String(notificationUrl))) return;
  const { pathname, search, origin } = new URL(withId(notificationUrl, id));
  await fetch((MESSAGES_TO ?? origin) + pathname + search).catch((error) =>
    console.warn("Besteron stand-in: message not delivered", error),
  );
}
