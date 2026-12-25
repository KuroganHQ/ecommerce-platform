import { afterEach, expect, test, vi } from "vitest";
import { app } from "./app.ts";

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
