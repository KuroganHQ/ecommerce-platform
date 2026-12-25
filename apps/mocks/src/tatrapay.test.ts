import { randomUUID } from "node:crypto";
import { afterEach, expect, test, vi } from "vitest";
import { app } from "./app.ts";

const authorize = (fields: Record<string, string>) =>
  app.request("/tatrapay/auth/oauth/v2/token", {
    method: "POST",
    body: new URLSearchParams({
      grant_type: "client_credentials",
      scope: "TATRAPAYPLUS",
      client_id: "l7demo",
      client_secret: "good",
      ...fields,
    }),
  });
const methods = (token: string, more: Record<string, string> = { "x-request-id": randomUUID() }) =>
  app.request("/tatrapay/v1/payments/methods", {
    headers: { authorization: `Bearer ${token}`, ...more },
  });
const tokenOf = async (client_id: string) =>
  ((await (await authorize({ client_id })).json()) as { access_token: string }).access_token;
afterEach(() => vi.useRealTimers());

test("the bank lists the methods and the banks of the contract", async () => {
  const token = await tokenOf("l7demo");
  const list = await methods(token);
  expect(list.status).toBe(200);
  expect(await list.json()).toMatchObject({
    paymentMethods: expect.arrayContaining([
      expect.objectContaining({
        paymentMethod: "BANK_TRANSFER",
        allowedBankProviders: expect.arrayContaining([
          expect.objectContaining({ providerCode: "TBSK", providerName: "Tatra banka" }),
        ]),
      }),
    ]),
  });
  const cards = await (await methods(await tokenOf("l7cardsonly"))).text();
  expect(cards).not.toContain("BANK_TRANSFER");
  vi.useFakeTimers({ now: Date.now() + 86_400_000 });
  expect((await methods(token)).status).toBe(401);
});

test("the bank refuses wrong keys, an incomplete request and an unknown token", async () => {
  const wrong = await authorize({ client_secret: "f".repeat(32) });
  expect([wrong.status, await wrong.json()]).toMatchObject([401, { error: "invalid_client" }]);
  expect((await authorize({ client_id: "" })).status).toBe(400);
  expect((await authorize({ scope: "" })).status).toBe(400);
  const unknown = await methods("unknown");
  expect([unknown.status, await unknown.json()]).toMatchObject([
    401,
    { errorCode: "TOKEN_INVALID" },
  ]);
  expect((await methods(await tokenOf("l7demo"), {})).status).toBe(400);
});

const SHOP = "http://api.localhost:8080/webhooks/tatrapay/return";
const payments = (token: string, method: string, path = "", more: RequestInit = {}) =>
  app.request(`/tatrapay/v1/payments${path}`, {
    ...more,
    method,
    headers: { authorization: `Bearer ${token}`, "x-request-id": randomUUID(), ...more.headers },
  });
const start = (token: string, headers: Record<string, string> = {}, amountValue = 12.5) =>
  payments(token, "POST", "", {
    headers: { "redirect-uri": SHOP, "ip-address": "127.0.0.1", ...headers },
    body: JSON.stringify({
      basePayment: { instructedAmount: { amountValue, currency: "EUR" } },
      bankTransfer: {},
    }),
  });
async function started(token: string) {
  const answer = await start(token);
  expect(answer.status).toBe(201);
  const made = (await answer.json()) as { paymentId: string; tatraPayPlusUrl: string };
  const page = `/tatrapay/v1/auth${new URL(made.tatraPayPlusUrl).search}`;
  const does = (what: string) =>
    app.request(page, { method: "POST", body: new URLSearchParams({ does: what }) });
  const status = async () =>
    (await (await payments(token, "GET", `/${made.paymentId}/status`)).json()) as unknown;
  return { id: made.paymentId, page, does, status };
}

test.each([
  ["pay", { authorizationStatus: "AUTH_DONE", status: "ACCC" }],
  ["refuse", { authorizationStatus: "AUTH_DONE", status: "RJCT" }],
  ["wait", { authorizationStatus: "PAY_METHOD_SELECTED", status: "PDNG" }],
  ["leave", { authorizationStatus: "PAY_METHOD_SELECTED", status: "RCVD" }],
])("%s at the bank ends as in its sandbox, and the link is used up", async (what, end) => {
  const token = await tokenOf("l7demo");
  const p = await started(token);
  expect(await p.status()).toEqual({ authorizationStatus: "NEW" });
  expect((await app.request(p.page)).status).toBe(200);
  expect((await app.request(p.page)).status, "opening it chooses nothing").toBe(200);
  const back = await p.does(what);
  expect(back.status).toBe(303);
  expect(back.headers.get("location")).toBe(
    `${SHOP}?paymentId=${p.id}&paymentMethod=BANK_TRANSFER`,
  );
  expect(await p.status()).toEqual({ ...end, selectedPaymentMethod: "BANK_TRANSFER" });
  expect((await app.request(p.page)).status).toBe(500);
  const late = await payments(token, "DELETE", `/${p.id}`);
  expect([late.status, await late.json()]).toMatchObject([400, { errorCode: "NOT_ALLOWED_OPER" }]);
});

test("only an untouched payment can be cancelled, and only by its own shop", async () => {
  const token = await tokenOf("l7demo");
  const p = await started(token);
  const other = await payments(await tokenOf("l7other"), "GET", `/${p.id}/status`);
  expect([other.status, await other.json()]).toMatchObject([
    400,
    { errorCode: "PAYMENT_NOT_FOUND" },
  ]);
  expect((await payments(token, "DELETE", `/${p.id}`)).status).toBe(200);
  expect(await p.status()).toEqual({ authorizationStatus: "CANCELLED_BY_TPP" });
  expect((await payments(token, "DELETE", `/${p.id}`)).status).toBe(400);
  expect((await app.request(p.page)).status).toBe(500);
});

test("the bank starts nothing without an address, for a part of a cent or without a token", async () => {
  const token = await tokenOf("l7demo");
  const refused = async (answer: Response) => [answer.status, await answer.json()];
  const illegal = [400, { errorCode: "ILLEGAL_ARGUMENT" }];
  expect(await refused(await start(token, { "redirect-uri": "" }))).toMatchObject(illegal);
  expect(await refused(await start(token, { "ip-address": "" }))).toMatchObject(illegal);
  expect(await refused(await start(token, {}, 1.005))).toMatchObject(illegal);
  expect((await start("unknown")).status).toBe(401);
});
