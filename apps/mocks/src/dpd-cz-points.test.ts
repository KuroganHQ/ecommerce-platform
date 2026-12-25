import { expect, test } from "vitest";
import { app } from "./app.ts";

interface Answer {
  code?: number;
  data?: { id?: string; items?: { id: string }[] };
}
const get = async (path: string) => {
  const res = await app.request(`/dpd-cz-points/${path}`);
  return { status: res.status, body: (res.ok ? await res.json() : {}) as Answer };
};
const list = async (country?: string) =>
  (await get(`get-all${country ? `?country=${country}` : ""}`)).body.data?.items ?? [];
const state = (body: unknown) =>
  app.request("/dpd-cz-points/_state", { method: "POST", body: JSON.stringify(body) });

test("the list has the points of one country, Czechia without a number", async () => {
  const czech = await list("203");
  expect(await list()).toEqual(czech);
  expect(czech.every((p) => p.id.startsWith("CZ"))).toBe(true);
  expect((await list("703"))[0]).toMatchObject({
    id: "SK90001",
    country_id: 703,
    postcode: "04001",
    pickup_network_type: "pickup_point",
    hours: { length: 7 },
  });
});

test("one point is found by its ID, closes, and the server can fail", async () => {
  const one = (id: string) => get(`GetParcelShopById?id=${id}&crossboarder=1`);
  expect((await get("GetParcelShopById?id=SK90001")).body.code, "only Czechia").toBe(404);
  expect((await get("GetParcelShopById?id=CZ90001")).body.code).toBe(200);
  expect((await one("SK90001")).body).toMatchObject({ code: 200, data: { id: "SK90001" } });
  const unknown = await one("CZ1");
  expect([unknown.status, unknown.body.code]).toEqual([200, 404]);
  const before = (await list("703")).length;
  await state({ closed: ["SK90001"] });
  expect((await one("SK90001")).body.code).toBe(404);
  expect(await list("703")).toHaveLength(before - 1);
  await state({ down: true });
  expect((await one("SK90001")).status).toBe(502);
  await state({});
  expect((await one("SK90001")).body.code).toBe(200);
});
