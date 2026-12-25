import type { Context, Hono } from "hono";
import { targetRefused } from "./inpost-points.ts";
import { labelPdf } from "./pdf.ts";

/**
 * InPost ShipX stand-in, written from https://dokumentacja-inpost.atlassian.net/wiki/spaces/PL
 * (pages 18153501, 18153611, 18153504, 18153509, 18153492, 18153477, 18153478, 53706753).
 */
const TOKEN = "demo-inpost";
const ORGANIZATION = "1001";
const STEP_MS = 300;
const OFFER_MS = 5 * 60_000;
const MAX_SHIPMENTS = 10_000;
interface Shipment {
  id: number;
  reference: string | null;
  recipient: string;
  service: string;
  createdAt: number;
  expiresAt: number;
  paidAt: number | null;
  payments: number;
  cod: number | null;
  insurance: number | null;
  stuck: boolean;
  moved: string | null;
}
const shipments = new Map<number, Shipment>();
let bankAccount = true;
let nextId = 800_001;
const OPERATIONS = ["organization", "create", "show", "buy", "label", "delete"];
interface Next {
  error?: string;
  lose?: boolean;
  holdMs?: number;
}
const next = new Map<string, Next>();
const TO_POINT = "inpost_locker_standard";
const SERVICES = ["inpost_courier_standard", TO_POINT];
const TEMPLATES = ["small", "medium", "large"];

const record = (value: unknown): Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
const filled = (value: unknown) => typeof value === "string" && value.trim().length > 0;
const atLeastOne = (value: unknown) => Number(value) >= 1;
const problem = (c: Context, status: 400 | 401 | 403 | 404, error: string, details?: object) =>
  c.json({ status, error, description: error, details: details ?? null }, status);

function validation(body: Record<string, unknown>) {
  const receiver = record(body.receiver);
  const address = record(receiver.address);
  const parcel = record(Array.isArray(body.parcels) ? body.parcels[0] : body.parcels);
  const size = record(parcel.dimensions);
  const wrong: Record<string, string[]> = {};
  if (Array.isArray(body.parcels) && !filled(parcel.id)) wrong.id = ["required"];
  if (!/^\d{9}$/.test(String(receiver.phone ?? ""))) wrong.phone = ["invalid"];
  if (
    !filled(receiver.company_name) &&
    !(filled(receiver.first_name) && filled(receiver.last_name))
  )
    wrong.company_name = ["required"];
  if (body.service === TO_POINT) {
    const target = record(body.custom_attributes).target_point;
    const refused = filled(target) ? targetRefused(String(target)) : "required";
    if (refused) wrong.target_point = [refused];
    if (!TEMPLATES.includes(String(parcel.template))) wrong.template = ["invalid"];
  } else {
    if (!filled(address.line1) && !(filled(address.street) && filled(address.building_number)))
      wrong.street = ["required"];
    if (!filled(address.city)) wrong.city = ["required"];
    if (!/^\d{2}-\d{3}$/.test(String(address.post_code ?? ""))) wrong.post_code = ["invalid"];
    if (!filled(address.country_code)) wrong.country_code = ["required"];
    if (![size.length, size.width, size.height].every(atLeastOne)) wrong.dimensions = ["required"];
    if (!atLeastOne(record(parcel.weight).amount)) wrong.weight = ["required"];
  }
  const cod = record(body.cod);
  if (body.cod && (!atLeastOne(cod.amount) || cod.currency !== "PLN")) wrong.cod = ["invalid"];
  if (body.cod && !(Number(record(body.insurance).amount) >= Number(cod.amount)))
    wrong.insurance = ["insurance_lower_than_cod"];
  const reference = String(body.reference ?? "");
  if (reference && (reference.length < 3 || reference.length > 100)) wrong.reference = ["invalid"];
  return Object.keys(wrong).length ? wrong : null;
}

function view(s: Shipment) {
  const now = Date.now();
  const paid = s.paidAt !== null && now >= s.paidAt + STEP_MS;
  const prepared = now >= s.createdAt + STEP_MS;
  const ready = prepared && !s.stuck;
  const unpaid = ready ? "offer_selected" : prepared ? "offers_prepared" : "created";
  const number = paid ? `6200000000000000${s.id}` : null;
  const offer = {
    id: s.id + 1_000_000,
    status: paid ? "bought" : now > s.expiresAt ? "expired" : "selected",
    expires_at: paid ? null : new Date(s.expiresAt).toISOString(),
    rate: null,
    currency: "PLN",
    unavailability_reasons: null,
  };
  return {
    id: s.id,
    status: s.moved ?? (paid ? "confirmed" : unpaid),
    tracking_number: number,
    return_tracking_number: s.moved === "returned_to_sender" ? `5200000000000000${s.id}` : null,
    cod: { amount: s.cod, currency: s.cod === null ? null : "PLN" },
    insurance: { amount: s.insurance, currency: s.insurance === null ? null : "PLN" },
    service: s.service,
    reference: s.reference,
    selected_offer: ready ? offer : null,
    offers: ready ? [offer] : [],
    transactions: paid ? Array(s.payments).fill({ status: "success" }) : [],
    created_at: new Date(s.createdAt).toISOString(),
  };
}

async function create(c: Context) {
  const body = record(await c.req.json().catch(() => null));
  if (!SERVICES.includes(String(body.service))) return problem(c, 400, "carrier_unavailable");
  const wrong = validation(body);
  if (wrong || shipments.size >= MAX_SHIPMENTS)
    return problem(c, 400, "validation_failed", wrong ?? {});
  const receiver = record(body.receiver);
  const now = Date.now();
  const shipment = {
    id: nextId++,
    reference: filled(body.reference) ? String(body.reference) : null,
    recipient: [receiver.first_name, receiver.last_name].filter(filled).join(" "),
    service: String(body.service),
    createdAt: now,
    expiresAt: now + STEP_MS + OFFER_MS,
    paidAt: body.only_choice_of_offer === true ? null : now,
    payments: body.only_choice_of_offer === true ? 0 : 1,
    cod: body.cod ? Number(record(body.cod).amount) : null,
    insurance: body.insurance ? Number(record(body.insurance).amount) : null,
    stuck: Boolean(body.cod) && !bankAccount,
    moved: null,
  };
  shipment.recipient ||= String(receiver.company_name);
  shipments.set(shipment.id, shipment);
  return c.json(view(shipment), 201);
}

async function buy(c: Context, s: Shipment) {
  const { offer_id } = record(await c.req.json().catch(() => null));
  const offer = view(s).selected_offer;
  if (!offer || offer.id !== offer_id || offer.status === "bought")
    return problem(c, 400, "offer_unavailable");
  if (offer.status === "expired") return problem(c, 400, "offer_expired");
  s.paidAt ??= Date.now();
  s.payments += 1;
  return c.json(view(s));
}

function label(c: Context, s: Shipment) {
  const number = view(s).tracking_number;
  if (!number) return problem(c, 400, "invalid_action");
  return c.body(new Uint8Array(labelPdf("InPost (mock)", number, s.recipient)), 200, {
    "content-type": "application/pdf",
  });
}

function remove(c: Context, s: Shipment) {
  if (!["created", "offers_prepared"].includes(view(s).status))
    return problem(c, 400, "invalid_action");
  shipments.delete(s.id);
  return c.body(null, 204);
}

async function answer(c: Context, operation: string, act: () => Response | Promise<Response>) {
  if (c.req.header("authorization") !== `Bearer ${TOKEN}`) return problem(c, 401, "unauthorized");
  const now = next.get(operation);
  next.delete(operation);
  if (now?.error) return problem(c, 400, now.error);
  const response = await act();
  if (now?.holdMs) await new Promise((resolve) => setTimeout(resolve, now.holdMs));
  return now?.lose ? c.text("Bad gateway", 502) : response;
}

export function inpostRoutes(app: Hono) {
  const organization = "/inpost/v1/organizations/:organization";
  const shipment = "/inpost/v1/shipments/:id";
  const own = (c: Context, act: () => Response | Promise<Response>) => () =>
    c.req.param("organization") === ORGANIZATION ? act() : problem(c, 403, "access_forbidden");
  const known = (c: Context, act: (s: Shipment) => Response | Promise<Response>) => () => {
    const s = shipments.get(Number(c.req.param("id")));
    return s ? act(s) : problem(c, 404, "resource_not_found");
  };
  app.get(organization, (c) =>
    answer(
      c,
      "organization",
      own(c, () => c.json({ id: Number(ORGANIZATION), services: SERVICES })),
    ),
  );
  app.post(`${organization}/shipments`, (c) =>
    answer(
      c,
      "create",
      own(c, () => create(c)),
    ),
  );
  app.get(shipment, (c) =>
    answer(
      c,
      "show",
      known(c, (s) => c.json(view(s))),
    ),
  );
  app.post(`${shipment}/buy`, (c) =>
    answer(
      c,
      "buy",
      known(c, (s) => buy(c, s)),
    ),
  );
  app.get(`${shipment}/label`, (c) =>
    answer(
      c,
      "label",
      known(c, (s) => label(c, s)),
    ),
  );
  app.delete(shipment, (c) =>
    answer(
      c,
      "delete",
      known(c, (s) => remove(c, s)),
    ),
  );
  app.get("/inpost/_shipments", (c) =>
    c.json([...shipments.values()].map((s) => ({ ...view(s), paid: s.paidAt !== null }))),
  );
  app.post("/inpost/_shipments/:id/expire", (c) => {
    const s = shipments.get(Number(c.req.param("id")));
    if (!s) return problem(c, 404, "resource_not_found");
    s.expiresAt = 0;
    return c.json(view(s));
  });
  app.post("/inpost/_shipments/:id/status", async (c) => {
    const s = shipments.get(Number(c.req.param("id")));
    const { status } = record(await c.req.json().catch(() => null));
    if (!s || !filled(status)) return problem(c, 404, "resource_not_found");
    s.moved = String(status);
    return c.json(view(s));
  });
  app.post("/inpost/_bank-account", async (c) => {
    bankAccount = record(await c.req.json().catch(() => null)).filled !== false;
    return c.json({ filled: bankAccount });
  });
  app.post("/inpost/_next/:operation", async (c) => {
    const operation = c.req.param("operation");
    if (!OPERATIONS.includes(operation)) return c.json({ error: "Unknown operation" }, 404);
    const { error, lose, holdMs } = record(await c.req.json().catch(() => null));
    next.set(operation, {
      lose: lose === true,
      holdMs: typeof holdMs === "number" ? Math.min(Math.max(holdMs, 0), 90_000) : 0,
      ...(typeof error === "string" ? { error } : {}),
    });
    return c.json({ operation });
  });
}
