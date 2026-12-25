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
