import { Hono } from "hono";
import { expect, test } from "vitest";
import { paypalRoutes } from "./paypal.ts";

interface Answer {
  error?: string;
  name?: string;
  access_token?: string;
  id?: string;
  webhooks?: object[];
}
const app = new Hono();
paypalRoutes(app);

const token = async (client: string, secret: string) => {
  const res = await app.request("/paypal/v1/oauth2/token", {
    method: "POST",
    headers: {
      authorization: `Basic ${Buffer.from(`${client}:${secret}`).toString("base64")}`,
      "content-type": "application/x-www-form-urlencoded",
    },
    body: "grant_type=client_credentials",
  });
  return { status: res.status, body: (await res.json()) as Answer };
};
const hooks = async (bearer: string, method = "GET", id = "", url?: string) => {
  const body = url && JSON.stringify({ url, event_types: [{ name: "CHECKOUT.ORDER.APPROVED" }] });
  const res = await app.request(`/paypal/v1/notifications/webhooks${id}`, {
    method,
    headers: { authorization: `Bearer ${bearer}`, "content-type": "application/json" },
    ...(body ? { body } : {}),
  });
  return { status: res.status, body: (res.status === 204 ? {} : await res.json()) as Answer };
};
const tokenOf = async (client: string, secret = "right") =>
  (await token(client, secret)).body.access_token ?? "";

test("a wrong secret gets no token, an empty one a token that may not list addresses", async () => {
  const wrong = await token("shop", "f".repeat(32));
  expect([wrong.status, wrong.body.error]).toEqual([401, "invalid_client"]);
  expect((await hooks(await tokenOf("shop", ""))).status).toBe(403);
  expect((await hooks("no-such-token")).status).toBe(401);
  expect(await hooks(await tokenOf("shop"))).toEqual({ status: 200, body: { webhooks: [] } });
});

test("an address is registered once, listed for its app alone and removed", async () => {
  const mine = await tokenOf("one");
  const url = "https://api.shop.example/webhooks/paypal/1/abc";
  const made = await hooks(mine, "POST", "", url);
  expect(made).toMatchObject({ status: 201, body: { url } });
  const again = await hooks(mine, "POST", "", url);
  expect([again.status, again.body.name]).toEqual([400, "WEBHOOK_URL_ALREADY_EXISTS"]);
  expect((await hooks(await tokenOf("two"))).body.webhooks).toEqual([]);
  expect((await hooks(mine)).body.webhooks).toMatchObject([{ id: made.body.id, url }]);
  expect((await hooks(mine, "DELETE", `/${made.body.id}`)).status).toBe(204);
  expect((await hooks(mine, "DELETE", `/${made.body.id}`)).status).toBe(404);
});

test("an app takes ten addresses, and one is full from the start", async () => {
  const mine = await tokenOf("many");
  for (let n = 1; n <= 10; n++)
    expect((await hooks(mine, "POST", "", `https://shop.example/${n}`)).status).toBe(201);
  for (const [bearer, url] of [
    [mine, "https://shop.example/11"],
    [await tokenOf("full-app"), "https://shop.example/1"],
  ] as const) {
    const refused = await hooks(bearer, "POST", "", url);
    expect([refused.status, refused.body.name]).toEqual([400, "WEBHOOK_NUMBER_LIMIT_EXCEEDED"]);
  }
});
