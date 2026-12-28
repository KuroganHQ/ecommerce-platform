import type { Hono } from "hono";

/**
 * Heureka's review questionnaire (Ověřeno zákazníky, Overené zákazníkmi), reached through
 * `HEUREKA_BASE_URL=http://mocks:4010/heureka` (dev only). Shapes and errors follow
 * https://github.com/heureka/overeno-zakazniky/blob/master/docs/api-documentation-en.md.
 *
 * - `POST /heureka/:country/shop-certification/v2/order/log`: an unknown key (32 zeros) is a 401;
 *   the key of 32 `f` takes the order and closes with a 504, like a lost answer.
 * - `GET /heureka/orders`, `DELETE /heureka/orders`: what arrived, without the key.
 */

export const UNKNOWN_KEY = "0".repeat(32);
export const SILENT_KEY = "f".repeat(32);
const ITEM_ID = /^[0-9A-Za-z/_-]{1,36}$/;
const MAX_ORDERS = 500;

interface Order {
  country: string;
  email: string;
  orderId: number;
  productItemIds: string[];
}
const orders: Order[] = [];

function read(country: string, body: Record<string, unknown>): Order | null {
  const { email, orderId, productItemIds = [] } = body;
  if (typeof email !== "string" || !email.includes("@")) return null;
  if (typeof orderId !== "number" || !Number.isSafeInteger(orderId) || orderId < 1) return null;
  if (!Array.isArray(productItemIds)) return null;
  if (!productItemIds.every((id) => typeof id === "string" && ITEM_ID.test(id))) return null;
  if (new Set(productItemIds).size !== productItemIds.length) return null;
  return { country, email, orderId, productItemIds };
}

export function heurekaRoutes(app: Hono) {
  app.post("/heureka/:country{cz|sk}/shop-certification/v2/order/log", async (c) => {
    if (!c.req.header("content-type")?.startsWith("application/json"))
      return c.json({ code: 415, message: "unsupported-media-type" }, 415);
    const body: unknown = await c.req.json().catch(() => null);
    if (typeof body !== "object" || body === null)
      return c.json({ code: 400, message: "bad-request" }, 400);
    const { apiKey, ...rest } = body as Record<string, unknown>;
    if (typeof apiKey !== "string" || apiKey.length !== 32 || apiKey === UNKNOWN_KEY)
      return c.json(
        { code: 401, message: "unauthorized", description: `Unknown API key "${apiKey}".` },
        401,
      );
    const order = read(c.req.param("country"), rest);
    if (!order) return c.json({ code: 400, message: "bad-request" }, 400);
    orders.push(order);
    if (orders.length > MAX_ORDERS) orders.shift();
    if (apiKey === SILENT_KEY) return c.body(null, 504);
    return c.json({ code: 200, message: "ok" });
  });
  app.get("/heureka/orders", (c) => c.json({ orders }));
  app.delete("/heureka/orders", (c) => {
    orders.length = 0;
    return c.body(null, 204);
  });
}
