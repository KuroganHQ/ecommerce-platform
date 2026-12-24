import { describe, expect, test } from "vitest";
import type { Schemas } from "./api.ts";
import {
  type Draft,
  emptyDraft,
  fillCustomer,
  knownFromOrder,
  mapUrl,
  orderInput,
  paymentEmail,
  people,
  pointMessage,
  stillMissing,
} from "./new-order.ts";

const market = { id: "m-cz", country_codes: ["CZ"] };
const address = {
  name: "Jana Nováková",
  company: "",
  street: "Dlouhá 12",
  city: "Praha",
  postal_code: "110 00",
  country: "CZ",
};
const line = { variant_id: "v1", name: "Taška", variant: "", sku: "T-1", image: null };
const point = {
  id: "4101",
  name: "Z-BOX Praha 1",
  street: "Dlouhá 1",
  city: "Praha",
  zip: "110 00",
  country: "CZ",
};
const draft = (more: Partial<Draft> = {}): Draft => ({ ...emptyDraft(market), ...more });

describe("what the server is asked to price", () => {
  test("an empty page asks only for the market", () => {
    expect(orderInput(draft())).toEqual({
      market_id: "m-cz",
      lines: [],
      customer_id: null,
      contact: null,
      addresses: null,
      shipping: null,
      payment: null,
    });
  });

  test("a full order for a company, delivered elsewhere", () => {
    const input = orderInput(
      draft({
        lines: [{ ...line, quantity: "2" }],
        customer_id: "c1",
        email: " jana@example.test ",
        phone: "",
        billing: { ...address, company: "Firma s.r.o." },
        buying: true,
        registration: "12345678",
        vat: "CZ12345678",
        tax: "left over from Slovakia",
        elsewhere: true,
        delivery: { ...address, name: "Sklad" },
        method_id: "s1",
        payment: "cod",
      }),
    );
    expect(input).toEqual({
      market_id: "m-cz",
      lines: [{ variant_id: "v1", quantity: 2 }],
      customer_id: "c1",
      contact: { email: "jana@example.test", phone: null },
      addresses: {
        billing: { ...address, company: "Firma s.r.o." },
        shipping: { ...address, name: "Sklad", company: null },
        company: { registration_number: "12345678", tax_number: null, vat_number: "CZ12345678" },
      },
      shipping: { method_id: "s1", pickup_point: null },
      payment: { method: "cod" },
    });
  });

  test("half-typed parts wait until they are whole", () => {
    const input = orderInput(
      draft({
        lines: [
          { ...line, quantity: "" },
          { ...line, variant_id: "v2", quantity: "1.5" },
        ],
        email: "jana@",
        billing: { ...address, street: " " },
        method_id: "pickup",
        needs_point: true,
      }),
    );
    expect(input).toMatchObject({ lines: [], contact: null, addresses: null, shipping: null });
    expect(orderInput(draft({ method_id: "pickup", needs_point: true, point })).shipping).toEqual({
      method_id: "pickup",
      pickup_point: point,
    });
  });
});

test("a company with nothing typed yet waits, and is never sent as a private buyer", () => {
  const buying = { billing: address, buying: true };
  expect(orderInput(draft(buying)).addresses).toBeNull();
  expect(orderInput(draft({ ...buying, vat: "CZ1" })).addresses).toBeNull();
  const named = { ...buying, billing: { ...address, company: "Firma" } };
  expect(orderInput(draft(named)).addresses).toBeNull();
  expect(orderInput(draft({ ...named, vat: "CZ1" })).addresses?.company).toEqual({
    registration_number: null,
    tax_number: null,
    vat_number: "CZ1",
  });
});

test("a pickup method without a point asks for the point, not for the method", () => {
  const missing = ["email", "shipping_method"];
  expect(stillMissing(missing, draft({ method_id: "p", needs_point: true }))).toEqual([
    "email",
    "pickup_point",
  ]);
  expect(stillMissing(missing, draft())).toEqual(missing);
});

describe("a customer who already ordered", () => {
  const order = {
    customer_id: null,
    order: {
      email: "jana@example.test",
      phone: "+420777123456",
      billing_address: { ...address, company: "Firma s.r.o.", phone: null },
      shipping_address: null,
      company: { name: "Firma s.r.o.", country: "CZ", registration_number: "12345678" },
    },
  } as unknown as Schemas["AdminOrder"];

  test("their last order fills the page in", () => {
    const now = draft();
    expect(fillCustomer(now, now, knownFromOrder(order))).toMatchObject({
      customer_id: null,
      email: "jana@example.test",
      phone: "+420777123456",
      billing: { ...address, company: "Firma s.r.o." },
      buying: true,
      registration: "12345678",
      elsewhere: false,
    });
  });

  test("what staff typed while the details were on their way stays", () => {
    const asked = draft();
    const now = draft({ phone: "+420600000000", billing: { ...asked.billing, city: "Brno" } });
    const filled = fillCustomer(now, asked, knownFromOrder(order));
    expect(filled.phone).toBe("+420600000000");
    expect(filled.billing).toMatchObject({ city: "Brno", street: "Dlouhá 12" });
    expect(filled.email).toBe("jana@example.test");
  });

  test("accounts and guests are one list, each person once", () => {
    const account = { id: "c1", email: "eva@example.test", name: "Eva" };
    const placed = (id: string, email: string, customer_name: string) => ({
      id,
      email,
      customer_name,
    });
    expect(
      people(
        [account],
        [
          placed("o3", "jana@example.test", "Jana Nová"),
          placed("o2", "eva@example.test", "Eva"),
          placed("o1", "jana@example.test", "Jana Stará"),
          placed("o0", "erased@erased.invalid", "x"),
        ],
      ),
    ).toEqual([
      { email: "eva@example.test", name: "Eva", customer_id: "c1" },
      { email: "jana@example.test", name: "Jana Nová", order_id: "o3" },
    ]);
  });
});

describe("the Packeta map", () => {
  const map = {} as Window;
  const said = (data: unknown, more = {}) =>
    pointMessage({ origin: "https://widget.packeta.com", source: map, data, ...more }, map, {
      origin: "https://widget.packeta.com",
    });
  const answer = {
    packetaWidgetMessage: true,
    packetaPoint: { ...point, id: 4101, country: "cz" },
  };

  test("opens at the address of the widget, without anything about the customer", () => {
    const url = mapUrl(
      { script_url: "https://widget.packeta.com/v6/www/js/library.js", api_key: "a b" },
      "CZ",
      "cs",
    );
    expect(url.href).toBe(
      "https://widget.packeta.com/v6/#/?apiKey=a+b&country=cz&language=cs&version=6",
    );
  });

  test("gives the chosen point, also as text", () => {
    expect(said(answer)).toEqual({ point });
    expect(said(JSON.stringify(answer))).toEqual({ point });
  });

  test("closed without a choice", () => {
    expect(said({ packetaWidgetMessage: true })).toEqual({ point: null });
  });

  test("other origins, other windows and other messages are ignored", () => {
    expect(said(answer, { origin: "https://evil.example" })).toBeUndefined();
    expect(said(answer, { source: {} as Window })).toBeUndefined();
    expect(said({ packetaPoint: answer.packetaPoint })).toBeUndefined();
    expect(said("not json")).toBeUndefined();
  });
});

describe("what the order page says after staff took the order", () => {
  const taken = (method: string, status: string, kind = "terms_sent", email = "j@example.test") =>
    paymentEmail({
      events: [{ kind }],
      order: { email, status, payment: { method } },
    } as unknown as Schemas["AdminOrder"]);

  test("the customer got a payment link, a QR code or a confirmation", () => {
    expect(taken("stripe", "pending")).toBe("stripe");
    expect(taken("bank_transfer", "pending")).toBe("bank_transfer");
    expect(taken("cod", "confirmed")).toBe("cod");
  });

  test("nothing once it moved on, for an order from the shop, or for erased details", () => {
    expect(taken("stripe", "confirmed")).toBeUndefined();
    expect(taken("bank_transfer", "cancelled")).toBeUndefined();
    expect(taken("cod", "shipped")).toBeUndefined();
    expect(taken("stripe", "pending", "legal_accepted")).toBeUndefined();
    expect(taken("cod", "confirmed", "terms_sent", "erased@erased.invalid")).toBeUndefined();
  });
});
