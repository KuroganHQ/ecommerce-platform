import { Hono } from "hono";
import { expect, test } from "vitest";
import { dpdCzRoutes } from "./dpd-cz.ts";

type Event = { status: { statusCode: string }; service: { code: string } };

const app = new Hono();
dpdCzRoutes(app);

const call = async (method: string, path: string, body?: unknown, key = "demo-dpd") => {
  const res = await app.request(`/dpd-cz/${path}`, {
    method,
    headers: { "x-api-key": key, "content-type": "application/json" },
    ...(body ? { body: JSON.stringify(body) } : {}),
  });
  const text = await res.text();
  return { status: res.status, text, body: /^[[{]/.test(text) ? JSON.parse(text) : {} };
};
const order = (change: object = {}) => ({
  customer: { dsw: "12345678901" },
  shipmentType: "Standard",
  sender: { it4emId: 2001 },
  receiver: {
    info: { name1: "Jana Nováková", contact: { email: "jana@example.test" } },
    address: {
      street: "Dlouhá 12/3a",
      city: "Praha",
      postalCode: "11000",
      country: { isoAlpha2: "CZ" },
    },
  },
  parcels: [{ weightGrams: 1000, references: { ref1: "1001" } }],
  references: { ref1: "1001-a" },
  services: { notification: true },
  ...change,
});
const create = (change?: object) => call("POST", "v1/shipments", [order(change)]);
const created = async () => (await create()).body[0].parcels[0].parcelNumbers.main as string;
const print = (number: string) =>
  call("POST", `v1/parcels/${number}/labels`, {
    printType: "PDF",
    printProperties: { pageSize: "A6", labelsPerPage: 1 },
  });
const parcel = async (number: string) =>
  (await call("GET", "_parcels")).body.find((p: { number: string }) => p.number === number);

test("the account lists its customer number and pickup address, a wrong key is refused", async () => {
  const [mine] = (await call("GET", "v1/me")).body.customers;
  expect(mine).toMatchObject({
    customer: { DSW: "12345678901", isActive: true },
    addresses: [{ it4emId: 2001, isActive: true }],
  });
  expect((await call("GET", "v1/me", undefined, "other")).status).toBe(401);
});

test("a parcel is only committed by printing, and printed again it keeps its number", async () => {
  const number = await created();
  expect(number).toMatch(/^\d{14}$/);
  expect((await parcel(number)).isPrinted).toBe(false);
  const first = await print(number);
  expect(Buffer.from(first.text, "base64").toString("latin1")).toContain("%PDF");
  expect((await parcel(number)).isPrinted).toBe(true);
  expect((await print(number)).text).toBe(first.text);
  expect((await print("13815000000000")).status).toBe(404);
});

test("the label shows the lines of the recipient, cut like at DPD", async () => {
  const { receiver } = order();
  const info = { ...receiver.info, name2: "Sklad B" };
  const address = { ...receiver.address, street: "Namesti Prezidenta Masaryka 123/45" };
  const { body } = await create({ receiver: { info, address: { ...address, houseNumber: "7a" } } });
  const pdf = Buffer.from((await print(body[0].parcels[0].parcelNumbers.main)).text, "base64");
  const text = pdf.toString("latin1");
  expect(text).toContain("(Namesti Prezidenta Masaryka 123)");
  for (const line of ["(Sklad B)", "(7a)", "(Praha)"]) expect(text).toContain(line);
});

test("a shipment DPD cannot take is refused with the path of the field", async () => {
  const { receiver } = order();
  const refusedAt = async (change: object) => {
    const { status, body } = await create(change);
    return [status, body.description?.[0]?.path];
  };
  const address = { ...receiver.address, street: "x".repeat(36) };
  expect(await refusedAt({ receiver: { ...receiver, address } })).toEqual([
    400,
    "0 -> receiver -> address -> street",
  ]);
  const info = { name1: "Jana Nováková" };
  expect(await refusedAt({ receiver: { ...receiver, info } })).toEqual([
    400,
    "0 -> receiver -> info -> contact",
  ]);
  const reached = (phone: string) => ({
    receiver: { ...receiver, info: { ...info, contact: { phone } } },
  });
  expect((await create(reached("1".repeat(31)))).status).toBe(200);
  expect(await refusedAt(reached("1".repeat(32)))).toEqual([
    400,
    "0 -> receiver -> info -> contact -> phone",
  ]);
  expect(await refusedAt({ customer: { dsw: "10987654321" } })).toEqual([401, undefined]);
  expect(await refusedAt({ sender: { it4emId: 1 } })).toEqual([400, "0 -> sender"]);
});

test("the answer of both calls can be lost after the work, or be a refusal", async () => {
  const before = (await call("GET", "_parcels")).body.length;
  await call("POST", "_next/create", { lose: true });
  expect((await create()).status).toBe(502);
  expect((await call("GET", "_parcels")).body).toHaveLength(before + 1);
  const number = await created();
  await call("POST", "_next/label", { lose: true });
  expect((await print(number)).status).toBe(502);
  expect((await parcel(number)).isPrinted).toBe(true);
  await call("POST", "_next/label", { status: 429 });
  expect((await print(number)).status).toBe(429);
  expect((await print(number)).status).toBe(200);
});

test("a parcel moves only when it is told to, on its way out and back", async () => {
  const number = await created();
  const track = async () => (await call("GET", `v2/parcels/${number}/tracking`)).body.parcelEvents;
  const move = (statusCode: string, back = false) =>
    call("POST", `_parcels/${number}/events`, { statusCode, back });
  expect(await track()).toEqual([]);
  await move("05");
  await move("13");
  await move("13", true);
  expect((await track()).map((e: Event) => [e.status.statusCode, e.service.code])).toEqual([
    ["05", "327"],
    ["13", "327"],
    ["13", "300"],
  ]);
  expect((await call("GET", "v2/parcels/13815000000000/tracking")).status).toBe(404);
});

test("cash is taken in the money of the country, by cash or card", async () => {
  const paying = async (cash: object) => {
    const { status, body } = await create({
      services: { notification: true, cashOnDelivery: cash },
    });
    return [status, body.description?.[0]?.path];
  };
  const cash = { amountCents: 129900, currency: "CZK", payment: "CashOrCard" };
  expect(await paying(cash)).toEqual([200, undefined]);
  expect((await call("GET", "_parcels")).body.at(-1).cash).toEqual(cash);
  const wrong = [400, "0 -> services -> cashOnDelivery"];
  expect(await paying({ ...cash, currency: "EUR" })).toEqual(wrong);
  expect(await paying({ ...cash, payment: "Cash" })).toEqual(wrong);
  expect(await paying({ ...cash, variableSymbol: "12345678901" })).toEqual(wrong);
  expect(await paying({ ...cash, variableSymbol: 1001 })).toEqual(wrong);
  expect(await paying({ ...cash, amountCents: "129900" })).toEqual(wrong);
});

test("a parcel goes only to a point of the list in the country of the recipient", async () => {
  const to = async (pickupPoint: unknown) => {
    const { status, body } = await create({ services: { notification: true, pickupPoint } });
    return [status, body.description?.[0]?.path];
  };
  expect(await to("CZ90002")).toEqual([200, undefined]);
  expect((await call("GET", "_parcels")).body.at(-1).point).toBe("CZ90002");
  for (const wrong of ["CZ1", "SK90001", 90002])
    expect(await to(wrong)).toEqual([400, "0 -> services -> pickupPoint"]);
});
