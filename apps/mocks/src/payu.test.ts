import { createHash } from "node:crypto";
import { afterEach, expect, test, vi } from "vitest";
import { app } from "./app.ts";
import { SECOND_KEY } from "./payu.ts";

const SECRET = "0123456789abcdef".repeat(2);
const authorize = (fields: Record<string, string>, type = "application/x-www-form-urlencoded") =>
  app.request("/payu/pl/standard/user/oauth/authorize", {
    method: "POST",
    headers: { "content-type": type },
    body: new URLSearchParams({
      grant_type: "client_credentials",
      client_id: "145227",
      client_secret: SECRET,
      ...fields,
    }).toString(),
  });
const methods = (token: string) =>
  app.request("/payu/api/v2_1/paymethods", { headers: { authorization: `Bearer ${token}` } });
afterEach(() => vi.useRealTimers());

test("PayU gives a token and the payment methods of the point of sale", async () => {
  const response = await authorize({});
  expect(response.status).toBe(200);
  const answer = (await response.json()) as { access_token: string };
  expect(answer).toMatchObject({ token_type: "bearer", grant_type: "client_credentials" });
  const list = await methods(answer.access_token);
  expect(list.status).toBe(200);
  expect(await list.json()).toMatchObject({
    payByLinks: expect.arrayContaining([expect.objectContaining({ value: "tatra" })]),
  });
  vi.useFakeTimers({ now: Date.now() + 43_200_000 });
  expect((await methods(answer.access_token)).status).toBe(401);
});

test("PayU refuses wrong keys, another form of request and an unknown token", async () => {
  expect((await authorize({ client_secret: "f".repeat(32) })).status).toBe(401);
  expect((await authorize({ client_secret: "short" })).status).toBe(401);
  expect((await authorize({ client_id: "" })).status).toBe(401);
  expect((await authorize({}, "application/json")).status).toBe(401);
  expect((await authorize({ grant_type: "password" })).status).toBe(400);
  expect((await methods("unknown")).status).toBe(401);
});

test("an order is paid on its page, and the shop gets a signed message", async () => {
  const { access_token } = (await (await authorize({})).json()) as { access_token: string };
  const headers = { authorization: `Bearer ${access_token}`, "content-type": "application/json" };
  const order = {
    merchantPosId: "145227",
    customerIp: "203.0.113.7",
    description: "Shop 1",
    currencyCode: "CZK",
    totalAmount: "20800",
    products: [{ name: "Shop 1", unitPrice: "20800", quantity: "1" }],
    extOrderId: "a-1",
    notifyUrl: "http://shop.test/notify",
    continueUrl: "http://shop.test/o/1",
  };
  const create = (more = {}) => {
    const body = JSON.stringify({ ...order, ...more });
    return app.request("/payu/api/v2_1/orders", { method: "POST", headers, body });
  };
  const made = await create();
  expect(made.status).toBe(302);
  const { orderId, redirectUri } = (await made.json()) as Record<string, string>;
  expect(await (await create({ validityTime: "60" })).json()).toMatchObject({ orderId });
  expect((await create({ totalAmount: "1" })).status).toBe(400);
  const messages = vi.spyOn(globalThis, "fetch").mockResolvedValue(new Response());
  const page = new URL(redirectUri ?? "").pathname;
  const paid = await app.request(page, { method: "POST", body: "does=pay" });
  expect(paid.headers.get("location")).toBe(order.continueUrl);
  const [url, sent] = messages.mock.calls[0] ?? [];
  expect(url).toBe(order.notifyUrl);
  const signature = createHash("md5").update(`${sent?.body}${SECOND_KEY}`).digest("hex");
  expect(new Headers(sent?.headers).get("openpayu-signature")).toContain(signature);
  expect((await create()).status).toBe(400);
  const seen = await app.request(`/payu/api/v2_1/orders/${orderId}`, { headers });
  const { orders } = (await seen.json()) as { orders: Record<string, unknown>[] };
  expect(orders[0]).toMatchObject({ status: "COMPLETED", totalAmount: "20800" });
  expect(orders[0]).not.toHaveProperty("redirectUri");

  const status = async (id = "") => {
    const read = await app.request(`/payu/api/v2_1/orders/${id}`, { headers });
    return ((await read.json()) as { orders: { status: string }[] }).orders[0]?.status;
  };
  const second = (await (await create({ extOrderId: "a-2" })).json()) as Record<string, string>;
  const does = (what: string) =>
    app.request(new URL(second.redirectUri ?? "").pathname, { method: "POST", body: what });
  await does("does=bank");
  expect(await status(second.orderId)).toBe("PENDING");
  const its = `/payu/api/v2_1/orders/${second.orderId}`;
  expect((await app.request(its, { method: "DELETE", headers })).status).toBe(200);
  await does("does=pay");
  expect(await status(second.orderId), "the bank paid, PayU keeps it cancelled").toBe("CANCELED");

  const third = (await (await create({ extOrderId: "a-3" })).json()) as Record<string, string>;
  const refused = await app.request(new URL(third.redirectUri ?? "").pathname, {
    method: "POST",
    body: "does=decline",
  });
  expect(refused.headers.get("location")).toBe(`${order.continueUrl}?error=501`);
});

test("a refund waits until it is finished or cancelled on its page", async () => {
  const { access_token } = (await (await authorize({})).json()) as { access_token: string };
  const headers = { authorization: `Bearer ${access_token}`, "content-type": "application/json" };
  const messages = vi.spyOn(globalThis, "fetch").mockResolvedValue(new Response());
  const made = await app.request("/payu/api/v2_1/orders", {
    method: "POST",
    headers,
    body: JSON.stringify({
      merchantPosId: "145227",
      customerIp: "203.0.113.7",
      description: "Shop 1",
      currencyCode: "CZK",
      totalAmount: "20800",
      products: [{ name: "Shop 1", unitPrice: "20800", quantity: "1" }],
      extOrderId: "r-1",
      notifyUrl: "http://shop.test/notify",
      continueUrl: "http://shop.test/o/1",
    }),
  });
  const { orderId } = (await made.json()) as { orderId: string };
  const path = `/payu/api/v2_1/orders/${orderId}/refunds`;
  const refund = async (extRefundId: string, amount: string) => {
    const body = JSON.stringify({ refund: { description: "1", extRefundId, amount } });
    const answer = await app.request(path, { method: "POST", headers, body });
    const { refund, status } = (await answer.json()) as {
      refund?: { refundId: string; status: string };
      status: { codeLiteral?: string };
    };
    return refund ?? status.codeLiteral;
  };
  const presses = (body: string) =>
    app.request(`/payu/pay/${orderId}/refunds`, { method: "POST", body });
  expect(await refund("a", "100")).toBe("TRANS_NOT_ENDED");
  await app.request(`/payu/pay/${orderId}`, { method: "POST", body: "does=pay" });

  const first = await refund("a", "7900");
  expect(first).toMatchObject({ extRefundId: "a", amount: "7900", status: "PENDING" });
  expect(await refund("a", "7900")).toEqual(first);
  expect(await refund("a", "1")).toBe("REFUND_IDEMPOTENCY_MISMATCH");
  expect(await refund("b", "12901")).toBe("AMOUNT_TO_BIG");
  const { refundId } = first as { refundId: string };
  messages.mockClear();
  await presses(`cancel=${refundId}`);
  const [, sent] = messages.mock.calls[0] ?? [];
  expect(JSON.parse(String(sent?.body))).toMatchObject({
    orderId,
    refund: { extRefundId: "a", status: "CANCELED" },
  });
  expect(await refund("a", "7900")).toMatchObject({ refundId, status: "CANCELED" });

  await presses("balance=1");
  expect(await refund("c", "20800")).toBe("NO_BALANCE");
  await presses("balance=1");
  const all = (await refund("c", "20800")) as { refundId: string };
  await presses(`quiet=${all.refundId}`);
  expect(messages).toHaveBeenCalledTimes(1);
  expect(await refund("d", "1")).toBe("PAID");
  const list = await app.request(path, { headers });
  const { refunds } = (await list.json()) as { refunds: { status: string }[] };
  expect(refunds.map((r) => r.status)).toEqual(["CANCELED", "FINALIZED"]);
});
