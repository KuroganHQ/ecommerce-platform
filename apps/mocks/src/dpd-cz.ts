import type { Context, Hono } from "hono";
import { isListed } from "./dpd-cz-points.ts";
import { labelPdf } from "./pdf.ts";

/**
 * DPD Czechia GeoAPI stand-in, written from https://geoapi.dpd.cz/v1/openapi and
 * https://geoapi.dpd.cz/public-docs/docs/basic-flows, tracking from /v2/openapi. DPD lists no error codes, so all but
 * the one for a missing key are made up here.
 */
const KEY = "demo-dpd";
const CUSTOMER = "12345678901";
const ADDRESS = 2001;
const MAX_PARCELS = 10_000;
interface Parcel {
  id: number;
  number: string;
  reference: string;
  lines: string;
  isPrinted: boolean;
  events: object[];
  cash: unknown;
  point: unknown;
}
const parcels = new Map<string, Parcel>();
let nextId = 1;
const OPERATIONS = ["me", "create", "label", "track"];
interface Next {
  status?: number;
  lose?: boolean;
  holdMs?: number;
}
const next = new Map<string, Next>();

const record = (value: unknown): Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
const filled = (value: unknown) => typeof value === "string" && value.trim().length > 0;
const problem = (c: Context, status: number, code: string, description?: object[]) =>
  c.json({ code, message: code, ...(description ? { description } : {}) }, status as 400);

function wrongFields(shipment: Record<string, unknown>, at: number) {
  const { info: rawInfo, address: rawAddress } = record(shipment.receiver);
  const info = record(rawInfo);
  const address = record(rawAddress);
  const contact = record(info.contact);
  const wrong: { path: string; message: string }[] = [];
  const refuse = (path: string, message: string) =>
    wrong.push({ path: `${at} -> ${path}`, message });
  const text = (path: string, value: unknown, max: number, required = true) => {
    if (required && !filled(value)) refuse(path, "Required");
    if (String(value ?? "").length > max)
      refuse(path, `String must contain at most ${max} character(s)`);
  };
  if (shipment.shipmentType !== "Standard") refuse("shipmentType", "Invalid enum value");
  if (record(shipment.sender).it4emId !== ADDRESS) refuse("sender", "Unknown customer address");
  text("receiver -> info -> name1", info.name1, 35);
  text("receiver -> info -> name2", info.name2, 35, false);
  text("receiver -> info -> contact -> phone", contact.phone, 31, false);
  text("receiver -> address -> street", address.street, 35);
  text("receiver -> address -> additionalInfo", address.additionalInfo, 35, false);
  text("receiver -> address -> city", address.city, 35);
  text("receiver -> address -> postalCode", address.postalCode, 7);
  if (!filled(record(address.country).isoAlpha2))
    refuse("receiver -> address -> country", "Required");
  if (record(shipment.services).notification && !filled(contact.phone) && !filled(contact.email))
    refuse("receiver -> info -> contact", "Phone or email is required");
  const { cashOnDelivery, pickupPoint } = record(shipment.services);
  if (pickupPoint !== undefined && !isListed(pickupPoint, record(address.country).isoAlpha2))
    refuse("services -> pickupPoint", "Unknown pickup point");
  if (cashOnDelivery) {
    const cash = record(cashOnDelivery);
    const currency = record(address.country).isoAlpha2 === "SK" ? "EUR" : "CZK";
    if (
      cash.currency !== currency ||
      cash.payment !== "CashOrCard" ||
      typeof cash.amountCents !== "number" ||
      cash.amountCents <= 0 ||
      typeof (cash.variableSymbol ?? "") !== "string" ||
      String(cash.variableSymbol ?? "").length > 10
    )
      refuse("services -> cashOnDelivery", "Invalid cash on delivery");
  }
  if (!Array.isArray(shipment.parcels) || shipment.parcels.length !== 1)
    refuse("parcels", "One parcel is required");
  return wrong;
}

/** The PDF has 31 characters for each line of the receiver. */
function printedLines(receiver: Record<string, unknown>) {
  const { name1, name2 } = record(receiver.info);
  const { street, houseNumber, additionalInfo, city } = record(receiver.address);
  return [name1, name2, street, houseNumber, additionalInfo, city]
    .filter(filled)
    .map((line) => String(line).slice(0, 31))
    .join("\n");
}

async function create(c: Context) {
  const body: unknown = await c.req.json().catch(() => null);
  if (!Array.isArray(body) || !body.length || parcels.size + body.length > MAX_PARCELS)
    return problem(c, 400, "ValidationError");
  const shipments = body.map(record);
  if (shipments.some((s) => record(s.customer).dsw !== CUSTOMER))
    return problem(c, 401, "UnauthorizedCustomerError");
  const wrong = shipments.flatMap(wrongFields);
  if (wrong.length) return problem(c, 400, "ValidationError", wrong);
  return c.json(
    shipments.map((shipment) => {
      const id = nextId++;
      const parcel = {
        id,
        number: `1381${String(id).padStart(10, "0")}`,
        reference: String(record(shipment.references).ref1 ?? ""),
        lines: printedLines(record(shipment.receiver)),
        isPrinted: false,
        events: [],
        cash: record(shipment.services).cashOnDelivery ?? null,
        point: record(shipment.services).pickupPoint ?? null,
      };
      parcels.set(parcel.number, parcel);
      return {
        ...shipment,
        id: id + 1_000_000,
        customer: { DSW: CUSTOMER, isActive: true, id: 1 },
        parcels: [{ id, isPrinted: false, parcelNumbers: { main: parcel.number } }],
      };
    }),
  );
}

async function label(c: Context) {
  const parcel = parcels.get(c.req.param("number") ?? "");
  if (!parcel) return problem(c, 404, "ParcelNotFoundError");
  const { printType, printProperties } = record(await c.req.json().catch(() => null));
  const { pageSize, labelsPerPage } = record(printProperties);
  if (printType !== "PDF" || pageSize !== "A6" || labelsPerPage !== 1)
    return problem(c, 400, "ValidationError");
  parcel.isPrinted = true;
  const pdf = labelPdf("DPD (mock)", parcel.number, parcel.lines);
  return c.body(pdf.toString("base64"), 200, { "content-type": "application/pdf" });
}

function track(c: Context) {
  const parcel = parcels.get(c.req.param("number") ?? "");
  if (!parcel) return problem(c, 404, "ParcelNotFoundError");
  const parcelInfo = { parcelId: parcel.id, parcelNumber: parcel.number };
  return c.json({ parcelInfo, parcelEvents: parcel.events });
}

function me(c: Context) {
  const address = {
    it4emId: ADDRESS,
    info: { name1: "Demo obchod" },
    address: {
      street: "Skladová 1",
      city: "Praha",
      postalCode: "11000",
      country: { isoAlpha2: "CZ" },
    },
    isActive: true,
  };
  return c.json({
    userAccount: { id: 1, apiKey: KEY },
    customers: [{ customer: { DSW: CUSTOMER, isActive: true, id: 1 }, addresses: [address] }],
  });
}

async function answer(c: Context, operation: string, act: () => Response | Promise<Response>) {
  const key = c.req.header("x-api-key");
  if (!key) return problem(c, 401, "UnauthorizedApiKeyNotProvidedError");
  if (key !== KEY) return problem(c, 401, "UnauthorizedError");
  const now = next.get(operation);
  next.delete(operation);
  if (now?.status) return problem(c, now.status, "MockedError");
  const response = await act();
  if (now?.holdMs) await new Promise((resolve) => setTimeout(resolve, now.holdMs));
  return now?.lose ? c.text("Bad gateway", 502) : response;
}

export function dpdCzRoutes(app: Hono) {
  app.get("/dpd-cz/v1/me", (c) => answer(c, "me", () => me(c)));
  app.post("/dpd-cz/v1/shipments", (c) => answer(c, "create", () => create(c)));
  app.post("/dpd-cz/v1/parcels/:number/labels", (c) => answer(c, "label", () => label(c)));
  app.get("/dpd-cz/v2/parcels/:number/tracking", (c) => answer(c, "track", () => track(c)));
  app.post("/dpd-cz/_parcels/:number/events", async (c) => {
    const parcel = parcels.get(c.req.param("number"));
    if (!parcel || parcel.events.length >= 100) return c.json({ error: "Unknown parcel" }, 404);
    const { statusCode, back } = record(await c.req.json().catch(() => null));
    parcel.events.push({
      id: String(parcel.events.length + 1),
      status: { statusCode: String(statusCode), description: `Stav ${statusCode}` },
      service: { code: back === true ? "300" : "327" },
      createdAt: new Date(Date.now() + parcel.events.length).toISOString(),
    });
    return c.json(parcel);
  });
  app.get("/dpd-cz/_parcels", (c) => c.json([...parcels.values()]));
  app.post("/dpd-cz/_next/:operation", async (c) => {
    const operation = c.req.param("operation");
    if (!OPERATIONS.includes(operation)) return c.json({ error: "Unknown operation" }, 404);
    const { status, lose, holdMs } = record(await c.req.json().catch(() => null));
    next.set(operation, {
      lose: lose === true,
      holdMs: typeof holdMs === "number" ? Math.min(Math.max(holdMs, 0), 90_000) : 0,
      ...(Number(status) >= 400 && Number(status) < 600 ? { status: Number(status) } : {}),
    });
    return c.json({ operation });
  });
}
