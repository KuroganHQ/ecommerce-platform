import { expect, test } from "vitest";
import { app } from "./app.ts";

const points = async (country: string) => {
  const res = await app.request(`/gls-points/${country}.json`);
  const { items } = res.ok ? ((await res.json()) as { items: unknown[] }) : { items: [] };
  return { status: res.status, items };
};
const state = (body: unknown) =>
  app.request("/gls-points/_state", { method: "POST", body: JSON.stringify(body) });

test("the points file lists a country, a point can close and the server can fail", async () => {
  expect((await points("hu")).items).toHaveLength(2);
  const { items } = await points("sk");
  expect(items[0]).toMatchObject({
    id: "SK04001-PSHOP901",
    contact: { countryCode: "SK", postalCode: "04001", city: "Košice" },
    type: "parcel-shop",
  });
  await state({ closed: ["SK04001-PSHOP901"] });
  expect((await points("sk")).items).toHaveLength(items.length - 1);
  await state({ down: true });
  expect((await points("sk")).status).toBe(502);
  await state({});
  expect((await points("sk")).items).toHaveLength(items.length);
});
