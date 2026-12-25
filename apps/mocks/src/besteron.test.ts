import { afterEach, expect, test, vi } from "vitest";
import { app } from "./app.ts";

const FORM = "application/x-www-form-urlencoded";
const KEYS = { gate: "demo-payment-key", passive: "demo-api-key" };
type Service = keyof typeof KEYS;

const authorize = (service: Service, fields: Record<string, string> = {}, type = FORM) =>
  app.request(`/besteron/${service}/api/v1/oauth2/token`, {
    method: "POST",
    headers: { "content-type": type },
    body: new URLSearchParams({
      grant_type: "client_credentials",
      client_id: "1234567890",
      client_secret: KEYS[service],
      ...fields,
    }).toString(),
  });
const token = async (service: Service, client_id = "1234567890") => {
  const answer = (await (await authorize(service, { client_id })).json()) as Record<string, string>;
  return answer.access_token ?? "";
};
const post = (path: string, bearer: string, body?: object) =>
  app.request(`/besteron/${path}`, {
    method: "POST",
    headers: { authorization: `Bearer ${bearer}`, "content-type": "application/json" },
    ...(body ? { body: JSON.stringify(body) } : {}),
  });
const ask = async (id: string, bearer: string) =>
  post(`passive/api/v1/payment-intents/${id}`, bearer);

const payment = (change = {}) => ({
  transactionType: "SALE",
  totalAmount: 11890,
  currencyCode: "CZK",
  orderNumber: "100001",
  language: "CS",
  paymentMethods: ["GIBACZPX", "CARD"],
  buyer: { email: "jana@example.test" },
  callback: {
    returnUrl: "http://shop.test/return",
    notificationUrl: "http://shop.test/webhooks/besteron",
  },
  items: [{ name: "Order 100001", type: "ITEM", amount: 11890, count: 1 }],
  validityTime: 900,
  setting: { hideRepeat: true },
  ...change,
});
const start = async (change = {}) => {
  const answer = await post("gate/api/v1/payment-intents", await token("gate"), payment(change));
  const { data } = (await answer.json()) as { data: Record<string, string> };
  return { status: answer.status, id: data?.transactionId ?? "", link: data?.redirectUrl ?? "" };
};
const choose = (link: string, does: string, method = "GIBACZPX") => {
  const { pathname, search } = new URL(link);
  const body = new URLSearchParams({ does, method }).toString();
  return app.request(pathname + search, {
    method: "POST",
    headers: { "content-type": FORM },
    body,
  });
};

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

test("each service of Besteron gives a token for its own key only", async () => {
  const answer = await (await authorize("gate")).json();
  expect(answer).toMatchObject({ token_type: "bearer", expires_in: 600 });
  expect((await authorize("passive")).status).toBe(200);
  expect((await authorize("gate", { client_secret: KEYS.passive })).status).toBe(401);
  expect((await authorize("passive", { client_secret: KEYS.gate })).status).toBe(401);
  expect((await authorize("gate", { client_id: "" })).status).toBe(401);
  const other = await authorize("gate", {}, "application/json");
  expect([other.status, await other.json()]).toMatchObject([401, { title: "Unauthorized" }]);
});

test("a token works at its own service for ten minutes", async () => {
  const unknown = "c027395e-71cb-464b-8af3-11838787e9fb";
  const passive = await token("passive");
  expect((await ask(unknown, passive)).status).toBe(204);
  expect((await ask("no-guid", passive)).status).toBe(400);
  expect((await ask(unknown, await token("gate"))).status).toBe(401);
  vi.useFakeTimers({ now: Date.now() + 600_000 });
  expect((await ask(unknown, passive)).status).toBe(401);
});

test("a payment is started, paid at the bank and reported by its ID only", async () => {
  const { status, id, link } = await start();
  expect(status).toBe(200);
  const passive = await token("passive");
  const seen = async () => (await (await ask(id, passive)).json()) as Record<string, unknown>;
  expect(await seen()).toMatchObject({
    transaction: {
      transactionId: id,
      status: "Created",
      paymentIntent: { totalAmount: 11890, currencyCode: "CZK", orderNumber: "100001" },
    },
  });
  const messages = vi.spyOn(globalThis, "fetch").mockResolvedValue(new Response());
  const back = await choose(link, "pay");
  expect(back.headers.get("location")).toBe(`http://shop.test/return?transactionId=${id}`);
  expect(messages.mock.calls.map(([url]) => url)).toEqual([
    `http://shop.test/webhooks/besteron?transactionId=${id}`,
  ]);
  expect(await seen()).toMatchObject({
    transaction: { status: "Completed", selectedPaymentMethod: "GIBACZPX" },
  });
  const foreign = await token("passive", "999");
  expect((await ask(id, foreign)).status, "another merchant does not see it").toBe(204);
});

test("a payment nobody finishes ends by its own time, a declined one at once", async () => {
  vi.spyOn(globalThis, "fetch").mockResolvedValue(new Response());
  const status = async (id: string) => {
    const answer = await ask(id, await token("passive"));
    return ((await answer.json()) as { transaction: { status: string } }).transaction.status;
  };
  const declined = await start();
  await choose(declined.link, "decline");
  expect(await status(declined.id)).toBe("Canceled");
  const waiting = await start();
  await choose(waiting.link, "bank");
  expect(await status(waiting.id)).toBe("WaitingForConfirmation");
  const left = await start();
  vi.useFakeTimers({ now: Date.now() + 900_000 });
  expect(await status(left.id)).toBe("Timeouted");
  expect((await choose(left.link, "pay")).headers.get("location")).toBeNull();
});

test("a start that lacks a needed field is refused with Besteron's error", async () => {
  const gate = await token("gate");
  for (const change of [
    { paymentMethods: [] },
    { buyer: {} },
    { items: [] },
    { callback: {} },
    { orderNumber: "2026-1" },
    { totalAmount: 0 },
    { validityTime: 2_592_001 },
  ]) {
    const answer = await post("gate/api/v1/payment-intents", gate, payment(change));
    expect([answer.status, await answer.json()], JSON.stringify(change)).toMatchObject([
      400,
      { data: null, errors: [{ errorCode: "PAYMENT_INTENT_ERROR", errorType: "validation" }] },
    ]);
  }
  expect((await post("gate/api/v1/payment-intents", "unknown", payment())).status).toBe(401);
});
