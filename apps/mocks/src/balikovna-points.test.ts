import { inflateRawSync } from "node:zlib";
import { expect, test } from "vitest";
import { app } from "./app.ts";

const list = async () => {
  const res = await app.request("/balikovna-points/ZV_BALIKOVNY.zip");
  const zip = Buffer.from(await res.arrayBuffer());
  if (res.status !== 200) return { status: res.status, rows: [] };
  const start = 30 + zip.readUInt16LE(26);
  const csv = inflateRawSync(zip.subarray(start, start + zip.readUInt32LE(18)));
  const text = new TextDecoder("windows-1250").decode(csv);
  return { status: res.status, rows: text.split("\r\n") };
};
const state = (body: unknown) =>
  app.request("/balikovna-points/_state", { method: "POST", body: JSON.stringify(body) });

test("the list has the format of the Post, a point can close and the server can fail", async () => {
  const { rows } = await list();
  expect(rows[0]).toMatch(/^PSC;NAZEV;ADRESA;TYP;PO_OD1;PO_DO1;PO_OD2;.*;NE_DO3;SOUR_X;SOUR_Y$/);
  const shop = rows.find((r) => r.startsWith("10002;"));
  expect(shop).toContain(
    "Praha 10 Květinářství & dárky;Vzorová 485/63, Vršovice, 10100, Praha;balíkovna partner;08:00;12:00;13:00;18:00;;;",
  );
  expect(shop?.split(";")).toHaveLength(48);
  await state({ closed: ["10002"] });
  expect((await list()).rows.some((r) => r.startsWith("10002;"))).toBe(false);
  await state({ down: true });
  expect((await list()).status).toBe(502);
  await state({});
  expect((await list()).rows).toEqual(rows);
});
