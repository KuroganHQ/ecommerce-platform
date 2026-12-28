import { createHash, createHmac } from "node:crypto";
import type { Context, Hono } from "hono";
import { isListed } from "./balikovna-points.ts";
import { labelPdf } from "./pdf.ts";

/**
 * Stand-in for the B2B API of Česká pošta, written from
 * https://www.postaonline.cz/dokumentaceapi/b2b/api//B2B3-ZSKService/B2B-ZSKService-1.14.0.yaml. That file lists no
 * codes of a refused parcel, these come from https://github.com/foton/czech_post_b2b_client.
 */
const TOKEN = "123e4567-e89b-12d3-a456-426614174000";
const SECRET = "ZGVtby1iYWxpa292bmE=";
const CONTRACT = "1112223334";
const CUSTOMER = "U219";
const OFFICE = "28002";
const LOCATION = 1;
const MAX_PARCELS = 10_000;

interface Parcel {
  number: string;
  record: string;
  lines: string;
  cash: number | null;
  services: unknown;
  bank: unknown;
  point: string;
  statuses: { id: string; date: string; text: string }[];
}
interface Transaction {
  polls: number;
  answer: object;
}
const parcels = new Map<string, Parcel>();
const transactions = new Map<string, Transaction>();
const nonces = new Set<string>();
const OPERATIONS = ["locations", "send", "result", "print", "track"];
interface Next {
  status?: number;
  lose?: boolean;
  holdMs?: number;
  polls?: number;
}
const next = new Map<string, Next>();

const record = (value: unknown): Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
const filled = (value: unknown): value is string =>
  typeof value === "string" && value.trim().length > 0;
const problem = (c: Context, status: number, message: string) =>
  c.json([{ code: status, status: String(status), message }], status as 400);
const said = (responseCode: number, responseText: string) => ({ responseCode, responseText });

function isSigned(c: Context, body: string) {
  const time = c.req.header("authorization-timestamp") ?? "";
  const [, nonce, signature] =
    /^CP-HMAC-SHA256 nonce="([0-9a-f-]{36})", ?signature="([^"]+)"$/.exec(
      c.req.header("authorization") ?? "",
    ) ?? [];
  const age = Math.floor(Date.now() / 1000) - Number(time);
  if (!nonce || nonces.has(nonce) || !(age >= 0 && age <= 60)) return false;
  const hash = body ? createHash("sha256").update(body).digest("hex") : "";
  const signed = createHmac("sha256", SECRET).update(`${hash};${time};${nonce}`).digest("base64");
  if (nonces.size > MAX_PARCELS) nonces.clear();
  nonces.add(nonce);
  return (
    c.req.header("api-token") === TOKEN &&
    (c.req.header("authorization-content-sha256") ?? "") === hash &&
    signature === signed
  );
}

function wrongHeader(header: Record<string, unknown>) {
  const yesterday = new Date(Date.now() - 24 * 60 * 60 * 1000).toISOString().slice(0, 10);
  if (header.customerID !== CUSTOMER) return said(10, "INVALID_CUSTOMER_ID");
  if (header.locationNumber !== LOCATION) return said(11, "INVALID_LOCATION");
  if (header.postCode !== OFFICE) return said(12, "INVALID_POST_CODE");
  if (!filled(header.transmissionDate) || header.transmissionDate < yesterday)
    return said(13, "INVALID_TRANSMISSION_DATE");
  return undefined;
}

function wrongCash(params: Record<string, unknown>) {
  if (!Number.isInteger(params.amount) || Number(params.amount) > 50_000)
    return said(177, "INVALID_AMOUNT");
  if (params.currency !== "CZK") return said(107, "INVALID_CURRENCY");
  if (!/^\d{1,10}$/.test(String(params.vsVoucher))) return said(108, "MISSING_VS");
  return undefined;
}

function wrongParcel(
  params: Record<string, unknown>,
  services: unknown[],
  to: Record<string, unknown>,
  bank: Record<string, unknown>,
) {
  const address = record(to.address);
  const weight = Number(params.weight);
  if (params.prefixParcelCode !== "NB") return said(310, "INVALID_PREFIX");
  if (!/^\d{1,5}(\.\d{1,3})?$/.test(String(params.weight)) || weight <= 0 || weight > 15)
    return said(104, "INVALID_WEIGHT");
  if (!filled(to.surname)) return said(114, "MISSING_SURNAME");
  if (!filled(to.emailAddress)) return said(250, "MISSING_REQUIRED_EMAIL");
  if (!to.emailAddress.includes("@")) return said(185, "INVALID_EMAIL");
  if (services.includes("7") !== (params.insuredValue !== undefined))
    return said(130, "MISSING_PRICE");
  if (Number(params.insuredValue ?? 0) > 50_000) return said(262, "INVALID_PRICE");
  const cash = services.filter((service) => service === "41" || service === "DU");
  if ((cash.length === 1) !== (params.amount !== undefined)) return said(124, "MISSING_AMOUNT");
  if (cash[0] === "DU" && !(filled(bank.account) && filled(bank.bank)))
    return said(131, "MISSING_AMOUNT_TYPE");
  if (address.street !== "Balíkovna" || !filled(address.city) || !isListed(address.zipCode))
    return said(247, "INVALID_ADRESS");
  return params.amount === undefined ? undefined : wrongCash(params);
}

function send(c: Context, body: unknown, polls: number) {
  const { parcelHeader, parcelDataList } = record(body);
  if (!Array.isArray(parcelDataList) || parcelDataList.length !== 1)
    return problem(c, 400, "One parcel is expected here");
  if (transactions.size >= MAX_PARCELS) return problem(c, 500, "Full");
  const data = record(parcelDataList[0]);
  const params = record(data.parcelParams);
  const to = record(data.parcelAddress);
  const services = Array.isArray(data.parcelServices) ? data.parcelServices : [];
  if (data.parcelServices !== undefined && !services.length)
    return problem(c, 400, "parcelServices needs at least one item");
  const { codBank } = record(parcelHeader);
  const wrong =
    wrongHeader(record(parcelHeader)) ?? wrongParcel(params, services, to, record(codBank));
  const id = `28x97-B2B-${String(transactions.size + 1).padStart(6, "0")}`;
  const take = (parcelCode: string, header: object, parcel: object) => {
    const list = [{ recordNumber: params.recordID, parcelCode, parcelStateResponse: [parcel] }];
    const answer = { StatusResponseList: [header], ResultSendParcelsList: list };
    transactions.set(id, { polls, answer });
    return c.json({ idTransaction: id }, 202);
  };
  if (wrong) return take("", said(19, "BATCH_INVALID"), wrong);
  const number = `NB${String(parcels.size + 1).padStart(10, "0")}F`;
  const { street, city, zipCode } = record(to.address);
  parcels.set(number, {
    number,
    record: String(params.recordID),
    lines: [`${to.firstName ?? ""} ${to.surname}`.trim(), street, `${zipCode} ${city}`].join("\n"),
    cash: params.amount === undefined ? null : Number(params.amount),
    services: data.parcelServices,
    bank: codBank,
    point: String(zipCode),
    statuses: [],
  });
  return take(number, said(1, "OK"), said(1, "OK"));
}

function result(c: Context) {
  const transaction = transactions.get(c.req.param("id") ?? "");
  if (!transaction) return problem(c, 404, "Unknown transaction");
  if (transaction.polls-- > 0) return c.body(null, 202);
  return c.json(transaction.answer);
}

function print(c: Context, body: unknown) {
  const { printingHeader, printingData } = record(body);
  const parcel = parcels.get(String(Array.isArray(printingData) ? printingData[0] : ""));
  if (record(printingHeader).customerID !== CUSTOMER || !parcel) {
    const refused = { printingStatusResponse: said(100, "INVALID_PARCEL_CODE") };
    return c.json({ printingHeaderResult: refused });
  }
  const pdf = labelPdf("Balikovna (mock)", parcel.number, parcel.lines);
  return c.json({
    printingHeaderResult: { printingHeader, printingStatusResponse: said(1, "OK") },
    printingDataResult: pdf.toString("base64"),
  });
}

function track(c: Context, body: unknown) {
  const { parcelIds } = record(body);
  const ids: unknown[] = Array.isArray(parcelIds) ? parcelIds : [];
  const known = ids.flatMap((id) => parcels.get(String(id)) ?? []);
  if (!known.length) return problem(c, 404, "Unknown parcel");
  return c.json({
    detail: known.map((p) => ({
      idParcel: p.number,
      parcelType: "NB",
      parcelStatuses: p.statuses,
    })),
  });
}

async function answer(
  c: Context,
  operation: string,
  act: (body: unknown, polls: number) => Response,
) {
  const raw = c.req.method === "POST" ? await c.req.text() : "";
  if (!isSigned(c, raw)) return problem(c, 401, "Unauthorized");
  const contract = c.req.query("idContract") ?? c.req.param("contract");
  if (contract && contract !== CONTRACT) return problem(c, 404, "Unknown contract");
  const now = next.get(operation);
  next.delete(operation);
  if (now?.status) return problem(c, now.status, "Mocked");
  const response = act(raw ? await c.req.json().catch(() => null) : null, now?.polls ?? 1);
  if (now?.holdMs) await new Promise((resolve) => setTimeout(resolve, now.holdMs));
  return now?.lose ? c.text("Bad gateway", 502) : response;
}

export function balikovnaRoutes(app: Hono) {
  app.get("/balikovna/location/idContract/:contract", (c) =>
    answer(c, "locations", () =>
      c.json([{ locationNumber: LOCATION, location: { locationName: "Demo obchod" } }]),
    ),
  );
  app.post("/balikovna/sendParcels", (c) =>
    answer(c, "send", (body, polls) => send(c, body, polls)),
  );
  app.get("/balikovna/sendParcels/idTransaction/:id", (c) => answer(c, "result", () => result(c)));
  app.post("/balikovna/parcelPrinting", (c) => answer(c, "print", (body) => print(c, body)));
  app.post("/balikovna/parcelStatus", (c) => answer(c, "track", (body) => track(c, body)));
  app.get("/balikovna/_parcels", (c) => c.json([...parcels.values()]));
  app.post("/balikovna/_parcels/:number/statuses", async (c) => {
    const parcel = parcels.get(c.req.param("number"));
    if (!parcel || parcel.statuses.length >= 100) return c.json({ error: "Unknown parcel" }, 404);
    const { id, text } = record(await c.req.json().catch(() => null));
    const date = new Date().toISOString().slice(0, 10);
    parcel.statuses.push({ id: String(id), date, text: filled(text) ? text : `Stav ${id}` });
    return c.json(parcel);
  });
  app.post("/balikovna/_next/:operation", async (c) => {
    const operation = c.req.param("operation");
    if (!OPERATIONS.includes(operation)) return c.json({ error: "Unknown operation" }, 404);
    const { status, lose, holdMs, polls } = record(await c.req.json().catch(() => null));
    next.set(operation, {
      lose: lose === true,
      holdMs: typeof holdMs === "number" ? Math.min(Math.max(holdMs, 0), 90_000) : 0,
      ...(typeof polls === "number" ? { polls } : {}),
      ...(Number(status) >= 400 && Number(status) < 600 ? { status: Number(status) } : {}),
    });
    return c.json({ operation });
  });
}
