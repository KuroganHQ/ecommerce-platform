import { createHash, randomUUID } from "node:crypto";
import type { Context, Hono } from "hono";

/**
 * PayU Europe REST API 2.1 stand-in, shapes from https://developers.payu.com/europe/api/. PayU
 * does not document which `error` a wrong client_secret gets: here `invalid_client`, as in OAuth 2.
 */
const tokens = new Map<string, { expires: number; pos: string }>();
const PAGE = process.env.PAYU_PAGE_URL ?? "http://mocks.localhost:8080/payu";
export const SECOND_KEY = "fedcba9876543210fedcba9876543210";
const orders = new Map<string, Record<string, unknown> & { status: string }>();
const MAX_ORDERS = 1_000;
const REFUSED_SECRET = "f".repeat(32);
const LIFETIME_S = 43_199;
const MAX_TOKENS = 1_000;

const unauthorized = (c: Context) =>
  c.json({ status: { statusCode: "UNAUTHORIZED", severity: "ERROR" } }, 401);

export function payuRoutes(app: Hono) {
  app.post("/payu/pl/standard/user/oauth/authorize", async (c) => {
    if (!c.req.header("content-type")?.startsWith("application/x-www-form-urlencoded"))
      return unauthorized(c);
    const form = new URLSearchParams(await c.req.text());
    const secret = form.get("client_secret") ?? "";
    if (form.get("grant_type") !== "client_credentials")
      return c.json(
        { error: "unsupported_grant_type", error_description: "Wrong grant type" },
        400,
      );
    if (
      !/^\d{1,20}$/.test(form.get("client_id") ?? "") ||
      !/^[0-9a-f]{32}$/.test(secret) ||
      secret === REFUSED_SECRET
    )
      return c.json({ error: "invalid_client", error_description: "Bad client credentials" }, 401);
    for (const [token, { expires }] of tokens) if (expires <= Date.now()) tokens.delete(token);
    if (tokens.size >= MAX_TOKENS) return c.json({ error: "token storage full" }, 507);
    const token = randomUUID();
    const pos = form.get("client_id") ?? "";
    tokens.set(token, { expires: Date.now() + LIFETIME_S * 1000, pos });
    return c.json({
      access_token: token,
      token_type: "bearer",
      expires_in: LIFETIME_S,
      grant_type: "client_credentials",
    });
  });
  app.get("/payu/api/v2_1/paymethods", (c) => {
    if (Number(c.req.header("content-length") ?? 0) > 0) return c.body(null, 403);
    if (!posOf(c)) return unauthorized(c);
    return c.json({
      payByLinks: [
        ["c", "Card"],
        ["tatra", "Tatra banka, a. s."],
        ["sporo", "Slovenská sporiteľňa, a. s."],
      ].map(([value, name]) => ({
        value,
        name,
        brandImageUrl: `http://static.payu.com/images/mobile/logos/pbl_${value}.png`,
        status: "ENABLED",
        minAmount: 50,
        maxAmount: 100_000,
      })),
    });
  });

  app.post("/payu/api/v2_1/orders", async (c) => {
    const pos = posOf(c);
    if (!pos) return unauthorized(c);
    const order = (await c.req.json()) as Record<string, unknown>;
    const needed = ["customerIp", "description", "currencyCode", "totalAmount", "products"];
    if (needed.some((field) => !order[field]) || order.merchantPosId !== pos)
      return answer(c, 400, "ERROR_VALUE_MISSING");
    const same = [...orders.values()].find((o) => o.extOrderId === order.extOrderId);
    if (same && (same.status !== "NEW" || same.totalAmount !== order.totalAmount))
      return answer(c, 400, "ERROR_ORDER_NOT_UNIQUE");
    if (orders.size >= MAX_ORDERS) return answer(c, 503, "SERVICE_NOT_AVAILABLE");
    const orderId = String(same?.orderId ?? randomUUID().replaceAll("-", "").toUpperCase());
    if (!same) orders.set(orderId, { ...order, orderId, status: "NEW" });
    const { extOrderId } = order;
    const redirectUri = `${PAGE}/pay/${orderId}`;
    c.header("location", redirectUri);
    return c.json({ status: { statusCode: "SUCCESS" }, redirectUri, orderId, extOrderId }, 302);
  });
  app.get("/payu/api/v2_1/orders/:id", (c) => {
    const order = ownOrder(c);
    if (!order) return answer(c, 404, "DATA_NOT_FOUND");
    return c.json({ orders: [order], status: { statusCode: "SUCCESS" } });
  });
  app.delete("/payu/api/v2_1/orders/:id", (c) => {
    const order = ownOrder(c);
    if (!order) return answer(c, 404, "DATA_NOT_FOUND");
    if (order.status !== "COMPLETED") order.status = "CANCELED";
    return c.json({ orderId: order.orderId, status: { statusCode: "SUCCESS" } });
  });
  app.post("/payu/api/v2_1/orders/:id/captures", (c) => {
    const order = ownOrder(c);
    if (order?.status !== "WAITING_FOR_CONFIRMATION") return answer(c, 400, "ERROR_VALUE_INVALID");
    order.status = "COMPLETED";
    return answer(c, 200, "SUCCESS");
  });

  app.get("/payu/pay/:id", (c) => {
    const order = orders.get(c.req.param("id"));
    if (order?.status !== "NEW" && order?.status !== "PENDING")
      return c.html("<h1>PayU (test)</h1><p>Closed.</p>");
    const button = (does: string, label: string) =>
      `<button name="does" value="${does}">${label}</button> `;
    const amount = `${Number(order.totalAmount) / 100} ${String(order.currencyCode)}`;
    return c.html(
      `<!doctype html><html lang="en"><title>PayU (test)</title><h1>PayU (test)</h1><p>${amount}</p>
<form method="post">${button("pay", "Pay")}${button("decline", "Decline")}${button("quiet", "Pay, but send no message")}${button("bank", "Go to the bank")}${button("back", "Back to the shop")}</form></html>`,
    );
  });
  app.post("/payu/pay/:id", async (c) => {
    const order = orders.get(c.req.param("id"));
    if (!order) return c.notFound();
    const does = new URLSearchParams(await c.req.text()).get("does");
    if (does === "bank") {
      if (order.status === "NEW") order.status = "PENDING";
      return c.redirect(`${PAGE}/pay/${order.orderId}`, 303);
    }
    if ((order.status === "NEW" || order.status === "PENDING") && does !== "back") {
      order.status = does === "decline" ? "CANCELED" : "COMPLETED";
      if (does !== "quiet") await notify(order);
    }
    const failed = does === "decline" ? "?error=501" : "";
    return c.redirect(`${order.continueUrl}${failed}`, 303);
  });
}

const answer = (c: Context, status: 200 | 400 | 404 | 503, statusCode: string) =>
  c.json({ status: { statusCode } }, status);

function posOf(c: Context): string | undefined {
  const token = /^Bearer (\S+)$/i.exec(c.req.header("authorization") ?? "")?.[1];
  const known = tokens.get(token ?? "");
  return known && known.expires > Date.now() ? known.pos : undefined;
}

function ownOrder(c: Context) {
  const order = orders.get(c.req.param("id") ?? "");
  return order && order.merchantPosId === posOf(c) ? order : undefined;
}

async function notify(order: Record<string, unknown>) {
  const body = JSON.stringify({ order });
  const signature = createHash("md5")
    .update(body + SECOND_KEY)
    .digest("hex");
  const header = `sender=checkout;signature=${signature};algorithm=MD5;content=DOCUMENT`;
  await fetch(String(order.notifyUrl), {
    method: "POST",
    headers: { "content-type": "application/json", "openpayu-signature": header },
    body,
  }).catch((error) => console.warn("PayU stand-in: message not delivered", error));
}
