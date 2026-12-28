import { beforeEach, expect, test } from "vitest";
import { app } from "./app.ts";
import { SILENT_KEY, UNKNOWN_KEY } from "./heureka.ts";

const KEY = "a1".repeat(16);
const order = {
  apiKey: KEY,
  email: "jana@example.test",
  orderId: 100001,
  productItemIds: ["T-1/M"],
};
const send = async (body: unknown, country = "cz", type = "application/json") => {
  const res = await app.request(`/heureka/${country}/shop-certification/v2/order/log`, {
    method: "POST",
    headers: { "content-type": type },
    body: JSON.stringify(body),
  });
  return res.status;
};
const arrived = async () =>
  ((await (await app.request("/heureka/orders")).json()) as { orders: unknown[] }).orders;

beforeEach(async () => {
  await app.request("/heureka/orders", { method: "DELETE" });
});

test("takes an order of either country and never shows the key", async () => {
  expect([await send(order), await send(order, "sk"), await send(order, "pl")]).toEqual([
    200, 200, 404,
  ]);
  const { apiKey: _, ...shown } = order;
  expect(await arrived()).toEqual([
    { country: "cz", ...shown },
    { country: "sk", ...shown },
  ]);
});

test("refuses what the documentation refuses", async () => {
  expect(await send({ ...order, apiKey: UNKNOWN_KEY })).toBe(401);
  expect(await send(order, "cz", "text/plain")).toBe(415);
  for (const wrong of [
    { email: undefined },
    { orderId: "A-1" },
    { productItemIds: ["TEE 1"] },
    { productItemIds: ["T-1", "T-1"] },
  ])
    expect(await send({ ...order, ...wrong }), JSON.stringify(wrong)).toBe(400);
  expect(await arrived()).toEqual([]);
});

test("the silent key takes the order and loses the answer", async () => {
  expect(await send({ ...order, apiKey: SILENT_KEY })).toBe(504);
  expect(await arrived()).toHaveLength(1);
});
