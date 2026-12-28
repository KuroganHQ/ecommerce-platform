import { afterEach, expect, test, vi } from "vitest";
import { app } from "./app.ts";

const authorize = (scope: string, client = "1000000001", secret = "cs_good") =>
  app.request("/gopay/oauth2/token", {
    method: "POST",
    headers: { authorization: `Basic ${btoa(`${client}:${secret}`)}` },
    body: new URLSearchParams({ grant_type: "client_credentials", scope }),
  });
const tokenOf = async (scope: string) =>
  ((await (await authorize(scope)).json()) as { access_token: string }).access_token;
const events = async (goid: string, token: string) =>
  await app.request(`/gopay/eshops/${goid}/events?max_items=1`, {
    headers: { authorization: `Bearer ${token}` },
  });
afterEach(() => vi.useRealTimers());

test("GoPay gives a token for the rights a client has", async () => {
  expect((await authorize("payment:read payment:write")).status).toBe(200);
  const wrong = await authorize("payment:read", "1000000001", `cs_${"f".repeat(32)}`);
  expect([wrong.status, await wrong.json()]).toMatchObject([
    401,
    { code: 401, error: "UNAUTHORIZED", path: "/oauth2/token" },
  ]);
  expect((await authorize("")).status).toBe(400);
  expect((await authorize("payment:read", "1000000403")).status).toBe(403);
  expect((await authorize("event:read", "1000000404")).status).toBe(403);
  expect((await authorize("payment:read", "1000000404")).status).toBe(200);
});

test("GoPay shows events of a known e-shop to a token that may read them", async () => {
  const token = await tokenOf("event:read");
  const list = await events("8123456789", token);
  expect([list.status, await list.json()]).toEqual([200, { items: [] }]);
  expect((await events("8000000000", token)).status).toBe(404);
  expect((await events("8123456789", await tokenOf("payment:read"))).status).toBe(403);
  expect((await events("8123456789", "unknown")).status).toBe(401);
  vi.useFakeTimers({ now: Date.now() + 900_000 });
  expect((await events("8123456789", token)).status).toBe(401);
});

const SHOP = "http://api.localhost:8080/webhooks/gopay";
const REQUEST = {
  amount: 12_900,
  currency: "CZK",
  order_number: "100001",
  customer: { email: "jana@example.test" },
  callback: { return_url: `${SHOP}/return`, notification_url: SHOP },
};
type Payment = { id: string; state: string; gw_url: string };

async function gopay() {
  const messages: string[] = [];
  vi.stubGlobal("fetch", async (url: string) => {
    messages.push(url);
    return new Response();
  });
  const token = await tokenOf("payment:read payment:write");
  const call = async (method: string, path: string, body?: unknown) => {
    const headers = { authorization: `Bearer ${token}`, "content-type": "application/json" };
    const answer = await app.request(`/gopay${path}`, {
      method,
      headers,
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });
    const json = (await answer.json().catch(() => null)) as Record<string, unknown>;
    return { status: answer.status, json };
  };
  const start = async () =>
    (await call("POST", "/eshops/8123456789/payments", REQUEST)).json as unknown as Payment;
  const page = (id: string, does: string) =>
    app.request(`/gopay/gw/${id}`, { method: "POST", body: new URLSearchParams({ does }) });
  const state = async (id: string) => (await call("GET", `/payments/${id}`)).json.state;
  const happens = (id: string, what: string) => call("POST", `/_payments/${id}/${what}`);
  return { messages, call, start, page, state, happens };
}
afterEach(() => vi.unstubAllGlobals());

test("a payment starts untouched, refuses unknown fields and ends as the customer chose", async () => {
  const { messages, call, start, page, state } = await gopay();
  const made = await call("POST", "/eshops/8123456789/payments", REQUEST);
  expect([made.status, made.json]).toMatchObject([
    201,
    { state: "CREATED", amount: 12_900, currency: "CZK", order_number: "100001" },
  ]);
  const extra = await call("POST", "/eshops/8123456789/payments", { ...REQUEST, lang: "CS" });
  expect([extra.status, extra.json.detail]).toEqual([400, "Unknown field: lang"]);
  for (const [does, ends, told] of [
    ["card", "PAID", 1],
    ["decline", "CANCELED", 1],
    ["quiet", "PAID", 0],
    ["bank", "PAYMENT_METHOD_CHOSEN", 0],
    ["qr", "CREATED", 0],
    ["back", "CREATED", 0],
  ] as const) {
    messages.length = 0;
    const { id } = await start();
    const back = await page(id, does);
    expect(back.headers.get("location")).toBe(`${SHOP}/return?id=${id}`);
    expect(await state(id)).toBe(ends);
    expect(messages).toEqual(told ? [`${SHOP}?id=${id}`] : []);
  }
});

test("each way of paying has its time", async () => {
  const { start, page, state } = await gopay();
  const [untouched, bank, qr] = [await start(), await start(), await start()];
  await page(bank.id, "bank");
  await page(qr.id, "qr");
  const now = Date.now();
  const states = () => [untouched, bank, qr].map(({ id }) => state(id));
  vi.useFakeTimers({ now: now + 600_000, toFake: ["Date"] });
  expect(await Promise.all(states())).toEqual(["CREATED", "PAYMENT_METHOD_CHOSEN", "CREATED"]);
  vi.setSystemTime(now);
  const later = async (hours: number) => {
    vi.setSystemTime(now + hours * 3_600_000 + 1_000);
    const token = await tokenOf("payment:read");
    const read = async ({ id }: Payment) => {
      const answer = await app.request(`/gopay/payments/${id}`, {
        headers: { authorization: `Bearer ${token}` },
      });
      return ((await answer.json()) as Payment).state;
    };
    return Promise.all([untouched, bank, qr].map(read));
  };
  expect(await later(1)).toEqual(["TIMEOUTED", "PAYMENT_METHOD_CHOSEN", "CREATED"]);
  expect(await later(97)).toEqual(["TIMEOUTED", "PAYMENT_METHOD_CHOSEN", "TIMEOUTED"]);
  expect(await later(169)).toEqual(["TIMEOUTED", "TIMEOUTED", "TIMEOUTED"]);
});

test("a bank payment is returned at once, a card first only whole and one at a time", async () => {
  const { messages, call, start, page, state, happens } = await gopay();
  const refund = async (id: string, amount: number) =>
    await call("POST", `/payments/${id}/refunds`, { amount });
  const bank = await start();
  expect((await refund(bank.id, 100)).status).toBe(409);
  await page(bank.id, "bank");
  await happens(bank.id, "arrives");
  expect((await refund(bank.id, 900)).json).toMatchObject({ state: "SUCCESS", amount: 900 });
  expect(await state(bank.id)).toBe("PARTIALLY_REFUNDED");
  expect((await refund(bank.id, 12_001)).status).toBe(400);
  expect((await refund(bank.id, 12_000)).status).toBe(201);
  expect(await state(bank.id)).toBe("REFUNDED");

  const card = await start();
  await page(card.id, "card");
  expect((await refund(card.id, 900)).status).toBe(409);
  await happens(card.id, "processed");
  expect((await refund(card.id, 900)).json).toMatchObject({ state: "REQUESTED" });
  expect((await refund(card.id, 900)).status).toBe(409);
  messages.length = 0;
  await happens(card.id, "refund-fails");
  expect([await state(card.id), messages]).toEqual(["PAID", []]);
  await refund(card.id, 12_900);
  await happens(card.id, "refund-succeeds");
  expect(await state(card.id)).toBe("REFUNDED");
  const list = (await call("GET", `/payments/${card.id}/refunds`)).json as unknown as Payment[];
  expect(list.map((r) => r.state)).toEqual(["SUCCESS", "FAILED"]);
});

test("the answer to a refund is lost once, the refund is made", async () => {
  const { call, start, page, happens } = await gopay();
  const { id } = await start();
  await page(id, "card");
  await happens(id, "processed");
  await happens(id, "loses-answer");
  const refund = () => call("POST", `/payments/${id}/refunds`, { amount: 900 });
  expect((await refund()).status).toBe(500);
  const made = await call("GET", `/payments/${id}/refunds`);
  expect(made.json).toMatchObject([{ state: "REQUESTED", amount: 900 }]);
  await happens(id, "refund-succeeds");
  expect((await refund()).status).toBe(201);
});
