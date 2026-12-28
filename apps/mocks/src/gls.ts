import { createHash } from "node:crypto";
import type { Context, Hono } from "hono";
import { labelPdf } from "./pdf.ts";

/**
 * MyGLS stand-in, written from https://api.mygls.hu/docs/MyGLS_API.pdf (ver. 25.12.11.) and its
 * sample files. The document does not say what a second GetPrintedLabels answers: here error 18.
 */
const USERNAME = "demo@gls.example";
const PASSWORD = [...createHash("sha512").update("demo-gls").digest()];
const COUNTRIES = ["cz", "sk", "hu"];
const MAX_PARCELS = 10_000;
interface Parcel {
  id: number;
  reference: string;
  recipient: string;
  number: number | null;
  cash: number;
  point: string | null;
}
const parcels = new Map<number, Parcel>();
let nextId = 700_001;
const ERRORS: Record<number, string> = {
  3: "Parcel ID list is empty",
  4: "Parcel ID not exists",
  6: "Parcel with this ID has different status than PRINTED",
  12: "Parcel list is empty",
  13: "Parcel validation issue",
  18: "Parcel label is already generated",
  23: "The house number cannot be 0",
  33: "The Content field is required",
  27: "User is not authorized to access to Client",
  34: "Value of TypeOfPrinter is invalid",
  9: "Parcel number not exists",
  48: "Invalid COD currency ISO code",
};
const METHODS = [
  "PrepareLabels",
  "GetPrintedLabels",
  "DeleteLabels",
  "GetDeliveryPoints",
  "GetParcelStatuses",
];
const CASH: Record<string, string> = { CZ: "CZK", SK: "EUR", HU: "HUF" };
const statuses = new Map<number, object[]>();
interface Next {
  error?: number;
  lose?: boolean;
  holdMs?: number;
}
const next = new Map<string, Next>();

const record = (value: unknown): Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
const list = (value: unknown): unknown[] => (Array.isArray(value) ? value : []);
const filled = (value: unknown) => typeof value === "string" && value.trim().length > 0;
const errors = (code: number, ids: number[] = []) => [
  { ErrorCode: code, ErrorDescription: ERRORS[code] ?? "Error", ParcelIdList: ids },
];

function addressError(value: unknown): number | null {
  const a = record(value);
  if (!["Name", "Street", "City", "ZipCode", "CountryIsoCode"].every((key) => filled(a[key])))
    return 13;
  if (a.HouseNumber === "0") return 23;
  return filled(a.HouseNumber) && !/^\d+$/.test(String(a.HouseNumber)) ? 13 : null;
}

function prepare(body: Record<string, unknown>) {
  const parcel = record(list(body.ParcelList)[0]);
  const refused = (code: number) => ({ ParcelInfoList: [], PrepareLabelsError: errors(code) });
  if (!list(body.ParcelList).length) return refused(12);
  if (parcel.ClientNumber !== 100000001) return refused(27);
  if (!filled(parcel.Content)) return refused(33);
  const wrong = addressError(parcel.PickupAddress) ?? addressError(parcel.DeliveryAddress);
  if (wrong) return refused(wrong);
  const cash = typeof parcel.CODAmount === "number" ? parcel.CODAmount : 0;
  const to = String(record(parcel.DeliveryAddress).CountryIsoCode);
  if (cash > 0 && parcel.CODCurrency !== CASH[to]) return refused(48);
  const point = list(parcel.ServiceList)
    .map(record)
    .find((s) => s.Code === "PSD");
  const pointId = record(point?.PSDParameter).StringValue;
  const contact = record(parcel.DeliveryAddress);
  const named = ["ContactName", "ContactPhone", "ContactEmail"].every((k) => filled(contact[k]));
  if (point && !(filled(pointId) && named)) return refused(13);
  if (!filled(body.WebshopEngine) || parcels.size >= MAX_PARCELS) return refused(13);
  const id = nextId++;
  const reference = String(parcel.ClientReference ?? "");
  const recipient = String(record(parcel.DeliveryAddress).Name);
  parcels.set(id, {
    id,
    reference,
    recipient,
    number: null,
    cash,
    point: point ? String(pointId) : null,
  });
  return {
    ParcelInfoList: [{ ClientReference: reference, ParcelId: id }],
    PrepareLabelsError: [],
  };
}

function print(body: Record<string, unknown>) {
  const id = Number(list(body.ParcelIdList)[0]);
  const parcel = parcels.get(id);
  const refused = (code: number) => ({
    Labels: null,
    GetPrintedLabelsErrorList: errors(code, [id]),
    PrintDataInfoList: [],
  });
  if (!list(body.ParcelIdList).length) return refused(3);
  if (!parcel) return refused(4);
  if (body.TypeOfPrinter !== "Thermo") return refused(34);
  if (parcel.number) return refused(18);
  parcel.number = 50_000_000_000 + id;
  return {
    Labels: [...labelPdf("GLS (mock)", String(parcel.number), parcel.recipient)],
    GetPrintedLabelsErrorList: [],
    PrintDataInfoList: [
      { ClientReference: parcel.reference, ParcelId: id, ParcelNumber: parcel.number },
    ],
  };
}

function remove(body: Record<string, unknown>) {
  const id = Number(list(body.ParcelIdList)[0]);
  return parcels.delete(id)
    ? {
        SuccessfullyDeletedList: [{ ParcelId: id, SubParcelIdList: [] }],
        DeleteLabelsErrorList: [],
      }
    : { SuccessfullyDeletedList: [], DeleteLabelsErrorList: errors(4, [id]) };
}

const printed = (number: number) => [...parcels.values()].some((p) => p.number === number);

function track(body: Record<string, unknown>) {
  const number = Number(body.ParcelNumber);
  return printed(number)
    ? {
        ParcelNumber: number,
        ParcelStatusList: statuses.get(number) ?? [],
        GetParcelStatusErrors: [],
      }
    : { ParcelNumber: number, ParcelStatusList: [], GetParcelStatusErrors: errors(9) };
}

function refusal(method: string, code: number) {
  if (method === "PrepareLabels") return { ParcelInfoList: [], PrepareLabelsError: errors(code) };
  if (method === "GetPrintedLabels")
    return { Labels: null, GetPrintedLabelsErrorList: errors(code) };
  if (method === "DeleteLabels") return { DeleteLabelsErrorList: errors(code) };
  if (method === "GetParcelStatuses") return { GetParcelStatusErrors: errors(code) };
  return { ErrorCode: code, ErrorDescription: ERRORS[code] ?? "Error" };
}

async function call(c: Context, method: string) {
  const body = record(await c.req.json().catch(() => null));
  if (!COUNTRIES.includes(c.req.param("country") ?? "")) return c.text("Unknown host", 404);
  if (body.Username !== USERNAME || JSON.stringify(body.Password) !== JSON.stringify(PASSWORD))
    return c.text("Unauthorized", 401);
  if (method === "GetDeliveryPoints" && !filled(body.CountryIsoCode))
    return c.text("CountryIsoCode is required", 400);
  const now = next.get(method);
  next.delete(method);
  if (now?.error) return c.json(refusal(method, now.error));
  const answers: Record<string, () => object> = {
    PrepareLabels: () => prepare(body),
    GetPrintedLabels: () => print(body),
    DeleteLabels: () => remove(body),
    GetParcelStatuses: () => track(body),
    GetDeliveryPoints: () => ({ ErrorCode: 0, IsChanged: false, Data: null }),
  };
  const answer = answers[method]?.();
  if (now?.holdMs) await new Promise((resolve) => setTimeout(resolve, now.holdMs));
  return now?.lose || !answer ? c.text("Bad gateway", 502) : c.json(answer);
}

export function glsRoutes(app: Hono) {
  for (const method of METHODS) {
    const service = method === "GetDeliveryPoints" ? "MasterDataService" : "ParcelService";
    app.post(`/gls/:country/${service}.svc/json/${method}`, (c) => call(c, method));
  }
  app.get("/gls/_parcels", (c) => c.json([...parcels.values()]));
  app.post("/gls/_status/:number", async (c) => {
    const number = Number(c.req.param("number"));
    if (!printed(number)) return c.json({ error: "Unknown parcel" }, 404);
    const { code, text } = record(await c.req.json().catch(() => null));
    const list = statuses.get(number) ?? [];
    const StatusDate = `/Date(${Date.now() + list.length}+0100)/`;
    list.unshift({ StatusCode: String(code), StatusDate, StatusDescription: String(text ?? "") });
    statuses.set(number, list);
    return c.json({ number, statuses: list.length });
  });
  app.post("/gls/_next/:method", async (c) => {
    const method = c.req.param("method");
    if (!METHODS.includes(method)) return c.json({ error: "Unknown method" }, 404);
    const { error, lose, holdMs } = record(await c.req.json().catch(() => null));
    const wait = typeof holdMs === "number" ? Math.min(Math.max(holdMs, 0), 90_000) : 0;
    next.set(method, {
      lose: lose === true,
      holdMs: wait,
      ...(typeof error === "number" ? { error } : {}),
    });
    return c.json({ method });
  });
}
