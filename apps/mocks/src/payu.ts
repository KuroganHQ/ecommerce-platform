import { randomUUID } from "node:crypto";
import type { Context, Hono } from "hono";

/**
 * PayU Europe REST API 2.1 stand-in: https://secure.payu.com. Shapes from PayU's public examples
 * (developers.payu.com/europe, read on 25 December 2026). PayU does not document its answer to a
 * wrong client_secret; 401 invalid_client is what OAuth 2 prescribes.
 */
const tokens = new Map<string, number>();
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
      return c.json({ error: "unsupported_grant_type" }, 400);
    if (
      !/^\d{1,20}$/.test(form.get("client_id") ?? "") ||
      !/^[0-9a-f]{32}$/.test(secret) ||
      secret === REFUSED_SECRET
    )
      return c.json({ error: "invalid_client", error_description: "Bad client credentials" }, 401);
    for (const [token, expires] of tokens) if (expires <= Date.now()) tokens.delete(token);
    if (tokens.size >= MAX_TOKENS) return c.json({ error: "token storage full" }, 507);
    const token = randomUUID();
    tokens.set(token, Date.now() + LIFETIME_S * 1000);
    return c.json({
      access_token: token,
      token_type: "bearer",
      expires_in: LIFETIME_S,
      grant_type: "client_credentials",
    });
  });
  app.get("/payu/api/v2_1/paymethods", (c) => {
    if (Number(c.req.header("content-length") ?? 0) > 0) return c.body(null, 403);
    const token = /^Bearer (\S+)$/i.exec(c.req.header("authorization") ?? "")?.[1];
    if (!token || (tokens.get(token) ?? 0) <= Date.now()) return unauthorized(c);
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
}
