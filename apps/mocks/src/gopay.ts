import { randomUUID } from "node:crypto";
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
const tokens = new Map<string, { expires: number; scopes: string[] }>();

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
    tokens.set(token, { expires: Date.now() + LIFETIME_S * 1000, scopes });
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
  500: ["INTERNAL_SERVER_ERROR", "Internal server error"],
} as const;

function refused(c: Context, code: keyof typeof WORDS) {
  const [error, message] = WORDS[code];
  const path = c.req.path.replace("/gopay", "");
  return c.json({ code, error, message, path, timestamp: new Date().toISOString() }, code);
}
