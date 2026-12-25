import { Hono } from "hono";
import { beforeEach, expect, test } from "vitest";
import { inpostPointRoutes } from "./inpost-points.ts";

const app = new Hono();
inpostPointRoutes(app);
interface Point {
  name: string;
  status: string;
  distance: number;
  address_details: { post_code: string };
}
interface Found {
  items: Point[];
  count: number;
  total_pages: number;
}
const ask = async (query: string, token = "demo-inpost") => {
  const res = await app.request(`/inpost-points/v1/points?${query}`, {
    headers: { authorization: `Bearer ${token}` },
  });
  const body = (res.status === 502 ? { items: [] } : await res.json()) as Found;
  return { status: res.status, body };
};
const names = async (query: string) => (await ask(query)).body.items.map((p) => p.name);
const set = (path: string, body: object) =>
  app.request(`/inpost-points/${path}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });

beforeEach(async () => {
  await set("_down", { down: false });
  await set("_points/WAW901M", { status: "Operating" });
});

test("a search needs the token of a shop", async () => {
  expect((await ask("name=WAW901M", "wrong")).status).toBe(401);
  expect((await ask("name=WAW901M")).status).toBe(200);
});

test("the nearest points to a postcode come first, up to the limit", async () => {
  const near =
    "type=parcel_locker&relative_post_code=00-718&sort_by=distance_to_relative_point&limit=3";
  const { body } = await ask(near);
  expect(body.items).toHaveLength(3);
  const distances = body.items.map((p) => p.distance);
  expect(distances).toEqual([...distances].sort((a, b) => a - b));
  expect(body.items[0]?.address_details.post_code).toBe("00-718");
  expect(await names("type=parcel_locker&relative_post_code=99-999")).toEqual([]);
});

test("a town is found as InPost spells it, with the number of its points", async () => {
  const { body } = await ask("type=parcel_locker&city=Łódź&per_page=20");
  expect([body.items.length, body.count, body.total_pages]).toEqual([20, 24, 2]);
  expect(await names("type=parcel_locker&city=Lodz")).toEqual([]);
});

test("the list for collecting leaves out closed points and those that only send", async () => {
  expect(await names("name=WAW901M,POP-WAW902,POP-WAW903")).toHaveLength(3);
  expect(await names("type=parcel_locker&name=WAW901M,POP-WAW902,POP-WAW903")).toEqual([
    "WAW901M",
    "POP-WAW902",
  ]);
  await set("_points/WAW901M", { status: "NonOperating" });
  expect(await names("type=parcel_locker&name=WAW901M")).toEqual([]);
  expect((await ask("name=WAW901M")).body.items[0]?.status).toBe("NonOperating");
});

test("cash on delivery is possible only where a point takes payment", async () => {
  const paying = await names("type=parcel_locker&city=Warszawa&payment_available=true");
  expect(paying).toContain("WAW901M");
  expect(paying).not.toContain("POP-WAW902");
});

test("InPost can fall silent", async () => {
  await set("_down", { down: true });
  expect((await ask("name=WAW901M")).status).toBe(502);
});
