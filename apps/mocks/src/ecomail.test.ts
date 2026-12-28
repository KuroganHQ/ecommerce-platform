import { expect, test, vi } from "vitest";
import { app } from "./app.ts";

const KEY = "ecomail-test-key-0001";
const json = { "content-type": "application/json" };
const call = async (method: string, path: string, body?: unknown, key = KEY) => {
  const response = await app.request(`/ecomail${path}`, {
    method,
    headers: { key, ...json },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  });
  return { status: response.status, headers: response.headers, body: await response.json() };
};
const subscribe = (email: string, more: object = {}) =>
  call("POST", "/lists/1/subscribe", {
    subscriber_data: { email, custom_fields: { LANGUAGE: "cs" } },
    update_existing: true,
    skip_confirmation: true,
    resubscribe: false,
    ...more,
  });
const status = async (email: string) => {
  const { body } = await call("GET", `/lists/1/subscriber/${encodeURIComponent(email)}`);
  return (body as { subscriber?: { status: number } }).subscriber?.status;
};
const person = (email: string, does: string) =>
  app.request("/ecomail/test/contacts", {
    method: "PUT",
    headers: json,
    body: JSON.stringify({ key: KEY, list: 1, email, does }),
  });

test("Ecomail shows the lists of an account and refuses a wrong key", async () => {
  expect((await call("GET", "/lists")).body).toMatchObject([
    { id: 1, name: "Newsletter" },
    { id: 2, name: "VIP" },
  ]);
  expect((await call("GET", "/lists", undefined, "refused-key-0001")).status).toBe(401);
  expect((await call("GET", "/lists/99/subscribers")).status).toBe(404);
  expect((await call("GET", "/lists", undefined, "old-key-0001")).status).toBe(200);
  await app.request("/ecomail/test/revoked", {
    method: "PUT",
    headers: json,
    body: JSON.stringify({ key: "old-key-0001" }),
  });
  expect((await call("GET", "/lists", undefined, "old-key-0001")).status).toBe(401);
});

test("a contact who left comes back only when that is asked for", async () => {
  expect(await status("jana@example.test")).toBeUndefined();
  expect((await subscribe("jana@example.test")).body).not.toHaveProperty("already_subscribed");
  expect((await subscribe("jana@example.test")).body).toMatchObject({ already_subscribed: true });
  const left = await call("DELETE", "/lists/1/unsubscribe", { email: "jana@example.test" });
  expect(left.body).toMatchObject({ status: 2, unsubscribed_at: expect.any(String) });
  const { body } = await call("GET", "/lists/1/subscriber/jana@example.test");
  expect((body as { subscriber: object }).subscriber).not.toHaveProperty("unsubscribed_at");
  expect((await call("POST", "/search", { query: "jana@example.test" })).body).toMatchObject([
    { list_id: 1, status: 2, unsubscribed_at: expect.any(String) },
  ]);
  await subscribe("jana@example.test");
  expect(await status("jana@example.test")).toBe(2);
  await subscribe("jana@example.test", { resubscribe: true });
  expect(await status("jana@example.test")).toBe(1);
  expect((await call("DELETE", "/subscribers/jana@example.test/delete")).body).toEqual({
    deleted: true,
  });
  expect(await status("jana@example.test")).toBeUndefined();
});

test("without a skipped confirmation the contact waits for it", async () => {
  await subscribe("eva@example.test", { skip_confirmation: false });
  expect(await status("eva@example.test")).toBe(6);
  expect((await subscribe("not-an-address")).status).toBe(422);
});

test("who left is read by pages", async () => {
  for (const n of [1, 2, 3]) {
    await subscribe(`p${n}@example.test`);
    await person(`p${n}@example.test`, "bounces");
  }
  const page = async (n: number) =>
    (await call("GET", `/lists/1/subscribers?status=bounced&per_page=2&page=${n}`)).body as {
      data: { email: string; status: number }[];
    };
  const [first, second] = [await page(1), await page(2)];
  expect(Object.keys(first).sort()).toEqual(["current_page", "data", "per_page", "total"]);
  expect(first).toMatchObject({ current_page: 1, per_page: 2, total: 3 });
  expect(first.data).toHaveLength(2);
  expect(second.data).toMatchObject([{ email: "p3@example.test", status: 4 }]);
});

test("a person who leaves is told to the list's address, an API call is not", async () => {
  const sent: unknown[] = [];
  vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
    sent.push([url, JSON.parse(String(init.body))]);
    return new Response();
  });
  const hook = "http://api:8000/webhooks/ecomail/t/secret";
  const set = { key: KEY, list: 1, url: hook };
  await app.request("/ecomail/test/webhook", {
    method: "PUT",
    headers: json,
    body: JSON.stringify(set),
  });
  await subscribe("ota@example.test");
  await person("ota@example.test", "leaves");
  await call("DELETE", "/lists/1/unsubscribe", { email: "ota@example.test" });
  vi.unstubAllGlobals();
  expect(sent).toMatchObject([
    [hook, { payload: { email: "ota@example.test", status: "UNSUBSCRIBED", status_code: 2 } }],
  ]);
});

test("Ecomail can be told to lose an answer or to ask for patience", async () => {
  const next = (trouble: string) =>
    app.request("/ecomail/test/trouble", {
      method: "PUT",
      headers: json,
      body: JSON.stringify({ key: KEY, trouble }),
    });
  await next("loses_answer");
  expect((await subscribe("lost@example.test")).status).toBe(502);
  expect(await status("lost@example.test")).toBe(1);
  await next("busy");
  const busy = await call("GET", "/lists");
  expect([busy.status, busy.headers.get("retry-after")]).toEqual([429, "30"]);
  expect((await call("GET", "/lists")).status).toBe(200);
});
