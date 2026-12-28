import { createHash, createHmac, randomUUID } from "node:crypto";
import { Hono } from "hono";
import { expect, test } from "vitest";
import { balikovnaRoutes } from "./balikovna.ts";

const app = new Hono();
balikovnaRoutes(app);

const TOKEN = "123e4567-e89b-12d3-a456-426614174000";
const SECRET = "ZGVtby1iYWxpa292bmE=";
interface Signing {
  secret?: string;
  nonce?: string;
  age?: number;
}
const call = async (method: string, path: string, body?: unknown, signing: Signing = {}) => {
  const raw = body === undefined ? "" : JSON.stringify(body);
  const time = String(Math.floor(Date.now() / 1000) - (signing.age ?? 0));
  const nonce = signing.nonce ?? randomUUID();
  const hash = raw ? createHash("sha256").update(raw).digest("hex") : "";
  const signature = createHmac("sha256", signing.secret ?? SECRET)
    .update(`${hash};${time};${nonce}`)
    .digest("base64");
  const res = await app.request(`/balikovna/${path}`, {
    method,
    headers: {
      "api-token": TOKEN,
      "authorization-timestamp": time,
      authorization: `CP-HMAC-SHA256 nonce="${nonce}", signature="${signature}"`,
      ...(raw ? { "authorization-content-sha256": hash } : {}),
    },
    ...(raw ? { body: raw } : {}),
  });
  const text = await res.text();
  return { status: res.status, body: /^[[{]/.test(text) ? JSON.parse(text) : {} };
};

const params = {
  recordID: "1001-a",
  prefixParcelCode: "NB",
  weight: "1.250",
  insuredValue: 499,
  currency: "CZK",
};
const to = {
  firstName: "Jana",
  surname: "Nováková",
  emailAddress: "jana@example.test",
  address: { street: "Balíkovna", city: "Praha 10", zipCode: "10002", isoCountry: "CZ" },
};
const today = new Date().toISOString().slice(0, 10);
const sending = (header: object = {}, parcel: object = {}) => ({
  parcelHeader: {
    transmissionDate: today,
    customerID: "U219",
    postCode: "28002",
    locationNumber: 1,
    ...header,
  },
  parcelDataList: [{ parcelParams: params, parcelServices: ["7"], parcelAddress: to, ...parcel }],
});
const outcome = async (header?: object, parcel?: object) => {
  const sent = await call("POST", "sendParcels?idContract=1112223334", sending(header, parcel));
  expect(sent.status).toBe(202);
  const path = `sendParcels/idTransaction/${sent.body.idTransaction}`;
  expect((await call("GET", path)).status, "processed later").toBe(202);
  const { StatusResponseList, ResultSendParcelsList } = (await call("GET", path)).body;
  return { all: StatusResponseList[0].responseCode, ...ResultSendParcelsList[0] };
};
const refusal = async (header?: object, parcel?: object) => {
  const { all, parcelCode, parcelStateResponse } = await outcome(header, parcel);
  expect([all, parcelCode]).toEqual([19, ""]);
  return parcelStateResponse[0].responseCode;
};
const parcels = async () => (await call("GET", "_parcels")).body;

test("only a fresh signature with the right secret is let in, and only once", async () => {
  const path = "location/idContract/1112223334";
  expect((await call("GET", path)).body[0].locationNumber).toBe(1);
  const nonce = randomUUID();
  expect((await call("GET", path, undefined, { nonce })).status).toBe(200);
  for (const wrong of [{ nonce }, { secret: "b3RoZXI=" }, { age: 62 }, { age: -5 }])
    expect((await call("GET", path, undefined, wrong)).status).toBe(401);
  expect((await call("GET", "location/idContract/9")).status).toBe(404);
});

test("a parcel is taken in, processed, printed and tracked", async () => {
  const { all, recordNumber, parcelCode } = await outcome();
  expect([all, recordNumber]).toEqual([1, "1001-a"]);
  expect(parcelCode).toMatch(/^NB\d{10}F$/);
  const printing = { printingHeader: { customerID: "U219" }, printingData: [parcelCode] };
  const { body } = await call("POST", "parcelPrinting?idContract=1112223334", printing);
  const pdf = Buffer.from(body.printingDataResult, "base64").toString("latin1");
  expect(pdf).toContain("(Jana Novakova)");
  expect(pdf).toContain("(10002 Praha 10)");
  await call("POST", `_parcels/${parcelCode}/statuses`, { id: "21", text: "Podáno" });
  const tracked = await call("POST", "parcelStatus", { parcelIds: [parcelCode] });
  expect(tracked.body.detail[0].parcelStatuses).toEqual([
    { id: "21", date: today, text: "Podáno" },
  ]);
  const unknown = await call("POST", "parcelPrinting", { ...printing, printingData: ["NB1"] });
  expect(unknown.body.printingHeaderResult.printingStatusResponse.responseCode).toBe(100);
});

test("a wrong parcel is taken in and refused later, and none exists", async () => {
  const before = (await parcels()).length;
  const address = { ...to.address, zipCode: "11000" };
  expect(await refusal({ customerID: "X" })).toBe(10);
  expect(await refusal({ locationNumber: 2 })).toBe(11);
  expect(await refusal({ transmissionDate: "2020-01-01" })).toBe(13);
  expect(await refusal({}, { parcelAddress: { ...to, address } })).toBe(247);
  expect(await refusal({}, { parcelAddress: { ...to, emailAddress: "" } })).toBe(250);
  expect(await refusal({}, { parcelParams: { ...params, weight: "15.001" } })).toBe(104);
  expect(await parcels()).toHaveLength(before);
});

test("cash needs its service, whole crowns and a variable symbol", async () => {
  const cash = { ...params, amount: 1300, vsVoucher: "1001" };
  const paying = (change: object, parcelServices = ["7", "41"]) =>
    refusal({}, { parcelServices, parcelParams: { ...cash, ...change } });
  expect(await paying({}, ["7"])).toBe(124);
  expect(await paying({ amount: 1299.5 })).toBe(177);
  expect(await paying({ amount: 50_001 })).toBe(177);
  expect(await paying({ currency: "EUR" })).toBe(107);
  expect(await paying({ vsVoucher: undefined })).toBe(108);
  await outcome({}, { parcelServices: ["7", "41"], parcelParams: cash });
  expect((await parcels()).at(-1).cash).toBe(1300);
});

test("cash to an account needs the account, and services are never an empty list", async () => {
  const cash = { ...params, amount: 1300, vsVoucher: "1001" };
  const parcel = { parcelServices: ["7", "DU"], parcelParams: cash };
  expect(await refusal({}, parcel)).toBe(131);
  const codBank = { prefixAccount: "19", account: "2000145399", bank: "0800" };
  await outcome({ codBank }, parcel);
  expect((await parcels()).at(-1).bank).toEqual(codBank);
  const abroad = { ...params, insuredValue: undefined, currency: undefined };
  const empty = sending({}, { parcelServices: [], parcelParams: abroad });
  expect((await call("POST", "sendParcels", empty)).status).toBe(400);
  await outcome({}, { parcelServices: undefined, parcelParams: abroad });
});

test("the answer to a sending can be lost after the work", async () => {
  const before = (await parcels()).length;
  await call("POST", "_next/send", { lose: true });
  expect((await call("POST", "sendParcels", sending())).status).toBe(502);
  expect(await parcels()).toHaveLength(before + 1);
  await call("POST", "_next/send", { status: 400 });
  expect((await call("POST", "sendParcels", sending())).status).toBe(400);
  expect(await parcels()).toHaveLength(before + 1);
});
