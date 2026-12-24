import type { Schemas } from "./api.ts";
import { isErased } from "./orders.ts";

export type Place = Record<
  "name" | "company" | "street" | "city" | "postal_code" | "country",
  string
>;

export interface DraftLine {
  variant_id: string;
  name: string;
  variant: string;
  sku: string;
  image: string | null;
  quantity: string;
}

export interface Draft {
  market_id: string;
  lines: DraftLine[];
  customer_id: string | null;
  email: string;
  phone: string;
  billing: Place;
  buying: boolean;
  registration: string;
  tax: string;
  vat: string;
  elsewhere: boolean;
  delivery: Place;
  method_id: string | null;
  needs_point: boolean;
  point: Schemas["PickupPoint"] | null;
  payment: Schemas["MethodKind"] | null;
}

type Known = Pick<
  Draft,
  | "customer_id"
  | "email"
  | "phone"
  | "billing"
  | "buying"
  | "registration"
  | "tax"
  | "vat"
  | "elsewhere"
  | "delivery"
>;

const blank = (country = ""): Place => ({
  name: "",
  company: "",
  street: "",
  city: "",
  postal_code: "",
  country,
});

export const emptyDraft = (market: Pick<Schemas["Market"], "id" | "country_codes">): Draft => ({
  market_id: market.id,
  lines: [],
  customer_id: null,
  email: "",
  phone: "",
  billing: blank(market.country_codes[0]),
  buying: false,
  registration: "",
  tax: "",
  vat: "",
  elsewhere: false,
  delivery: blank(market.country_codes[0]),
  method_id: null,
  needs_point: false,
  point: null,
  payment: null,
});

const whole = (place: Place) =>
  [place.name, place.street, place.city, place.postal_code].every((v) => v.trim());
export const companyNamed = (d: Draft) => Boolean(d.billing.company.trim());
export const companyNumbered = (d: Draft) =>
  [d.registration, d.vat].some((number) => number.trim());
const sent = (place: Place) => ({ ...place, company: place.company.trim() || null });

export const validEmail = (email: string) => /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim());
export const validQuantity = (quantity: string) => /^[1-9]\d{0,2}$/.test(quantity.trim());

export function orderInput(d: Draft): Schemas["ManualOrder"] {
  const email = d.email.trim();
  return {
    market_id: d.market_id,
    lines: d.lines.flatMap(({ variant_id, quantity }) =>
      validQuantity(quantity) ? [{ variant_id, quantity: Number(quantity) }] : [],
    ),
    customer_id: d.customer_id,
    contact: validEmail(email) ? { email, phone: d.phone.trim() || null } : null,
    addresses:
      whole(d.billing) &&
      (!d.elsewhere || whole(d.delivery)) &&
      (!d.buying || (companyNamed(d) && companyNumbered(d)))
        ? {
            billing: sent(d.billing),
            shipping: d.elsewhere ? sent(d.delivery) : null,
            company: d.buying
              ? {
                  registration_number: d.registration.trim() || null,
                  tax_number: (d.billing.country === "SK" && d.tax.trim()) || null,
                  vat_number: d.vat.trim() || null,
                }
              : null,
          }
        : null,
    shipping:
      d.method_id && (!d.needs_point || d.point)
        ? { method_id: d.method_id, pickup_point: d.needs_point ? d.point : null }
        : null,
    payment: d.payment ? { method: d.payment } : null,
  };
}

export const stillMissing = (missing: readonly string[], d: Draft): string[] =>
  missing.map((part) =>
    part === "shipping_method" && d.method_id && d.needs_point && !d.point ? "pickup_point" : part,
  );

type Stored = Omit<Schemas["OrderAddress"], "phone">;
const place = (a: Stored): Place => ({
  name: a.name,
  company: a.company ?? "",
  street: a.street,
  city: a.city,
  postal_code: a.postal_code,
  country: a.country,
});

export function knownFromOrder({ customer_id, order }: Schemas["AdminOrder"]): Known {
  const billing = order.billing_address ?? order.shipping_address;
  const { company, shipping_address: delivery } = order;
  return {
    customer_id: customer_id ?? null,
    email: order.email,
    phone: order.phone ?? billing?.phone ?? "",
    billing: billing ? place(billing) : blank(),
    buying: company != null,
    registration: company?.registration_number ?? "",
    tax: company?.tax_number ?? "",
    vat: company?.vat_number ?? "",
    elsewhere: delivery != null && order.billing_address != null,
    delivery: delivery ? place(delivery) : blank(),
  };
}

export function knownFromAccount(c: Schemas["CustomerDetail"]): Known {
  const [address] = c.addresses;
  return {
    customer_id: c.id,
    email: c.email,
    phone: c.phone ?? address?.phone ?? "",
    billing: address ? place(address) : { ...blank(), name: c.name ?? "" },
    buying: false,
    registration: "",
    tax: "",
    vat: "",
    elsewhere: false,
    delivery: blank(),
  };
}

export function fillCustomer(now: Draft, asked: Draft, known: Known): Draft {
  const merge = <T extends object>(current: T, before: T, next: Partial<T>): T => {
    const out = { ...current };
    for (const key of Object.keys(next) as (keyof T)[]) {
      const value = next[key];
      if (value !== undefined && current[key] === before[key]) out[key] = value;
    }
    return out;
  };
  const address = (key: "billing" | "delivery") =>
    merge(now[key], asked[key], {
      ...known[key],
      country: known[key].country || now[key].country,
    });
  const { billing: _billing, delivery: _delivery, ...rest } = known;
  return {
    ...merge(now, asked, rest),
    billing: address("billing"),
    delivery: address("delivery"),
  };
}

export type Person = { email: string; name: string } & (
  | { customer_id: string; order_id?: undefined }
  | { order_id: string; customer_id?: undefined }
);

export function people(
  accounts: readonly Pick<Schemas["CustomerSummary"], "id" | "email" | "name">[],
  orders: readonly Pick<Schemas["AdminOrderSummary"], "id" | "email" | "customer_name">[],
): Person[] {
  const found = new Map<string, Person>();
  for (const { id, email, name } of accounts)
    found.set(email, { email, name: name ?? "", customer_id: id });
  for (const { id, email, customer_name } of orders)
    if (!isErased(email) && !found.has(email))
      found.set(email, { email, name: customer_name ?? "", order_id: id });
  return [...found.values()];
}

export function mapUrl(widget: Schemas["PacketaWidget"], country: string, language: string): URL {
  const url = new URL("/v6/", widget.script_url);
  url.hash = `/?${new URLSearchParams({
    apiKey: widget.api_key,
    country: country.toLowerCase(),
    language,
    version: "6",
  })}`;
  return url;
}

function field(of: unknown, name: string): unknown {
  return typeof of === "object" && of !== null ? Reflect.get(of, name) : undefined;
}

function pickupPoint(raw: unknown): Schemas["PickupPoint"] | null {
  const text = (name: string) => {
    const value = field(raw, name);
    return typeof value === "string" || typeof value === "number" ? String(value) : "";
  };
  const point = {
    id: text("id"),
    name: text("name"),
    street: text("street"),
    city: text("city"),
    zip: text("zip"),
    country: text("country").toUpperCase(),
  };
  return Object.values(point).every(Boolean) ? point : null;
}

export function pointMessage(
  event: Pick<MessageEvent, "origin" | "source" | "data">,
  frame: Window | null | undefined,
  map: Pick<URL, "origin">,
): { point: Schemas["PickupPoint"] | null } | undefined {
  if (!frame || event.source !== frame || event.origin !== map.origin) return undefined;
  let data: unknown = event.data;
  if (typeof data === "string") {
    try {
      data = JSON.parse(data);
    } catch {
      return undefined;
    }
  }
  if (!field(data, "packetaWidgetMessage")) return undefined;
  return { point: pickupPoint(field(data, "packetaPoint")) };
}

export function paymentEmail(
  data: Pick<Schemas["AdminOrder"], "events" | "order">,
): "stripe" | "bank_transfer" | "cod" | undefined {
  const { email, status, payment } = data.order;
  if (isErased(email) || !data.events.some((e) => e.kind === "terms_sent")) return undefined;
  if (payment.method === "cod") return status === "confirmed" ? "cod" : undefined;
  return status === "pending" && payment.method !== "fake" ? payment.method : undefined;
}
