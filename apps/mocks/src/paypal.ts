import { randomBytes, randomUUID } from "node:crypto";
import type { Context, Hono } from "hono";

/**
 * PayPal REST stand-in for tokens and webhooks. It answers as PayPal's sandbox did on 2026-12-25,
 * but also takes http addresses, because the API of a local stack has no other.
 */
const REFUSED_SECRET = "f".repeat(32);
const FULL_APP = "full-app";
const ROOM = 10;
const LIFETIME_S = 32_400;
const MAX_TOKENS = 1_000;
const MAX_APPS = 1_000;

interface Hook {
  id: string;
  url: string;
  event_types: unknown;
}
const tokens = new Map<string, { expires: number; client: string; weak: boolean }>();
const apps = new Map<string, Hook[]>();

const newId = () => randomBytes(9).toString("hex").slice(0, 17).toUpperCase();
const refuse = (c: Context, status: 400 | 401 | 403 | 404, name: string) =>
  c.json({ name, message: name, details: [], links: [] }, status);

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

/** The hooks of the caller's app, or the refusal. */
function open(c: Context): Hook[] | Response {
  const bearer = /^Bearer (\S+)$/i.exec(c.req.header("authorization") ?? "")?.[1];
  const known = tokens.get(bearer ?? "");
  if (!known || known.expires <= Date.now()) return refuse(c, 401, "AUTHENTICATION_FAILURE");
  return known.weak ? refuse(c, 403, "NOT_AUTHORIZED") : hooksOf(known.client);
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
}
