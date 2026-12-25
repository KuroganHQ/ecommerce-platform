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
