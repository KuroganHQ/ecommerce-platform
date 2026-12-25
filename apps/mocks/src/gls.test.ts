import { createHash } from "node:crypto";
import { beforeEach, expect, test } from "vitest";
import { app } from "./app.ts";

const login = {
  Username: "demo@gls.example",
  Password: [...createHash("sha512").update("demo-gls").digest()],
};
const post = (path: string, body: unknown) =>
  app.request(`/gls/${path}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
interface Answer {
  ErrorCode: number;
  Labels: number[];
  ParcelInfoList: { ParcelId: number }[];
  PrintDataInfoList: { ParcelNumber: number }[];
  ParcelStatusList: { StatusCode: string }[];
  GetParcelStatusErrors: { ErrorCode: number }[];
  SuccessfullyDeletedList: { ParcelId: number }[];
  PrepareLabelsError: { ErrorCode: number }[];
  GetPrintedLabelsErrorList: { ErrorCode: number }[];
}
const call = async (method: string, body: object = {}) => {
  const service = method === "GetDeliveryPoints" ? "MasterDataService" : "ParcelService";
  const res = await post(`cz/${service}.svc/json/${method}`, { ...login, ...body });
  return { status: res.status, body: (res.ok ? await res.json() : {}) as Partial<Answer> };
};
const place = {
  Name: "Jana Nováková",
  Street: "Dlouhá",
  HouseNumber: "12",
  City: "Praha",
  ZipCode: "110 00",
  CountryIsoCode: "CZ",
};
const parcel = (change: object = {}) => ({
  WebshopEngine: "test",
  ParcelList: [
    {
      ClientNumber: 100000001,
      ClientReference: "1001-a",
      Content: "1001",
      PickupAddress: place,
      DeliveryAddress: place,
      ...change,
    },
  ],
});
const print = (id: number) =>
  call("GetPrintedLabels", { ParcelIdList: [id], TypeOfPrinter: "Thermo" });
let id = 0;
beforeEach(async () => {
  id = (await call("PrepareLabels", parcel())).body.ParcelInfoList?.[0]?.ParcelId ?? 0;
});

test("a label is made once and gone after deleting", async () => {
  const printed = await print(id);
  expect(Buffer.from(printed.body.Labels ?? []).toString()).toContain("%PDF");
  expect(printed.body.PrintDataInfoList?.[0]).toMatchObject({ ParcelId: id });
  expect((await print(id)).body.GetPrintedLabelsErrorList?.[0]?.ErrorCode).toBe(18);
  const gone = await call("DeleteLabels", { ParcelIdList: [id] });
  expect(gone.body.SuccessfullyDeletedList?.[0]?.ParcelId).toBe(id);
  expect((await print(id)).body.GetPrintedLabelsErrorList?.[0]?.ErrorCode).toBe(4);
});

test("a wrong login, client number or address is refused", async () => {
  const wrong = { ...login, Password: [1] };
  const path = "cz/MasterDataService.svc/json/GetDeliveryPoints";
  expect((await post(path, wrong)).status).toBe(401);
  expect((await call("GetDeliveryPoints")).status).toBe(400);
  expect((await call("GetDeliveryPoints", { CountryIsoCode: "CZ" })).body.ErrorCode).toBe(0);
  for (const [change, code] of [
    [{ ClientNumber: 2 }, 27],
    [{ Content: "" }, 33],
    [{ DeliveryAddress: { ...place, City: "" } }, 13],
    [{ DeliveryAddress: { ...place, HouseNumber: "12a" } }, 13],
  ] as const) {
    const { body } = await call("PrepareLabels", parcel(change));
    expect(body.PrepareLabelsError?.[0]?.ErrorCode).toBe(code);
  }
});

test("the next answer can be an error, or lost after the work was done", async () => {
  await post("_next/GetPrintedLabels", { error: 6 });
  expect((await print(id)).body.GetPrintedLabelsErrorList?.[0]?.ErrorCode).toBe(6);
  await post("_next/GetPrintedLabels", { lose: true });
  expect((await print(id)).status).toBe(502);
  expect((await print(id)).body.GetPrintedLabelsErrorList?.[0]?.ErrorCode).toBe(18);
});

test("a printed parcel has the statuses it was given, cash is in the currency of the country", async () => {
  const number = (await print(id)).body.PrintDataInfoList?.[0]?.ParcelNumber;
  await post(`_status/${number}`, { code: "1", text: "Handed over" });
  await post(`_status/${number}`, { code: "5", text: "Delivered" });
  const { body } = await call("GetParcelStatuses", { ParcelNumber: number });
  expect(body.ParcelStatusList?.map((s) => s.StatusCode)).toEqual(["5", "1"]);
  const unknown = await call("GetParcelStatuses", { ParcelNumber: 1 });
  expect(unknown.body.GetParcelStatusErrors?.[0]?.ErrorCode).toBe(9);
  const cash = (CODCurrency: string) =>
    call("PrepareLabels", parcel({ CODAmount: 100, CODCurrency }));
  expect((await cash("EUR")).body.PrepareLabelsError?.[0]?.ErrorCode).toBe(48);
  expect((await cash("CZK")).body.ParcelInfoList).toHaveLength(1);
});

test("a parcel to a pickup point needs the point and a contact", async () => {
  const ServiceList = [{ Code: "PSD", PSDParameter: { StringValue: "CZ11000-PSHOP901" } }];
  const contact = { ContactName: "Jana", ContactPhone: "+420777123456", ContactEmail: "j@x.test" };
  const refused = await call("PrepareLabels", parcel({ ServiceList }));
  expect(refused.body.PrepareLabelsError?.[0]?.ErrorCode).toBe(13);
  const DeliveryAddress = { ...place, ...contact };
  const made = await call("PrepareLabels", parcel({ ServiceList, DeliveryAddress }));
  expect(made.body.ParcelInfoList).toHaveLength(1);
});
