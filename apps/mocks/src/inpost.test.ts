import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { app } from "./app.ts";

const call = async (method: string, path: string, body?: object, token = "demo-inpost") => {
  const res = await app.request(`/inpost/${path}`, {
    method,
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    ...(body ? { body: JSON.stringify(body) } : {}),
  });
  const text = await res.text();
  return { status: res.status, text, body: text.startsWith("{") ? JSON.parse(text) : {} };
};
const order = (change: object = {}) => ({
  receiver: {
    first_name: "Jan",
    last_name: "Kowalski",
    email: "jan@example.test",
    phone: "888000000",
    address: {
      line1: "Cybernetyki 10",
      city: "Warszawa",
      post_code: "02-677",
      country_code: "PL",
    },
  },
  parcels: [
    {
      id: "1",
      dimensions: { length: 380, width: 640, height: 80, unit: "mm" },
      weight: { amount: 1, unit: "kg" },
    },
  ],
  service: "inpost_courier_standard",
  reference: "1001-a",
  only_choice_of_offer: true,
  ...change,
});
const create = (change?: object) =>
  call("POST", "v1/organizations/1001/shipments", order(change)).then((r) => r.body.id as number);
const show = (id: number) => call("GET", `v1/shipments/${id}`).then((r) => r.body);
const buy = (id: number, offer_id: number) => call("POST", `v1/shipments/${id}/buy`, { offer_id });

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
});
afterEach(() => {
  vi.useRealTimers();
});
const later = (ms = 1_000) => vi.setSystemTime(Date.now() + ms);

test("a shipment waits unpaid until its offer is bought, and is paid once", async () => {
  const id = await create();
  expect(await show(id)).toMatchObject({ status: "created", selected_offer: null });
  later();
  const { status, selected_offer: offer, tracking_number } = await show(id);
  expect([status, tracking_number]).toEqual(["offer_selected", null]);
  expect((await call("GET", `v1/shipments/${id}/label`)).body.error).toBe("invalid_action");
  expect((await buy(id, offer.id)).body).toMatchObject({
    status: "offer_selected",
    transactions: [],
  });
  later();
  expect(await show(id)).toMatchObject({
    status: "confirmed",
    transactions: [{ status: "success" }],
  });
  expect((await buy(id, offer.id)).body.error).toBe("offer_unavailable");
  expect((await call("GET", `v1/shipments/${id}/label`)).text).toContain("%PDF");
  expect((await call("DELETE", `v1/shipments/${id}`)).body.error).toBe("invalid_action");
});

test("a parcel to a point names the point and a size, and needs no address", async () => {
  const receiver = { first_name: "Jan", last_name: "Kowalski", phone: "888000000" };
  const toPoint = {
    service: "inpost_locker_standard",
    receiver,
    custom_attributes: { target_point: "WAW901M" },
    parcels: [{ id: "1", template: "small" }],
  };
  expect(await show(await create(toPoint))).toMatchObject({ service: "inpost_locker_standard" });
  const refused = await call(
    "POST",
    "v1/organizations/1001/shipments",
    order({ ...toPoint, custom_attributes: {}, parcels: [{ id: "1" }] }),
  );
  expect(refused.body.details).toEqual({ target_point: ["required"], template: ["invalid"] });
  for (const [target_point, why] of [
    ["NOWHERE1", "does_not_exist"],
    ["POP-WAW903", "invalid_box_machine_function"],
  ]) {
    const change = { ...toPoint, custom_attributes: { target_point } };
    const answer = await call("POST", "v1/organizations/1001/shipments", order(change));
    expect(answer.body).toMatchObject({
      error: "validation_failed",
      details: { target_point: [why] },
    });
  }
});

test("a second purchase before the first one shows is paid as well", async () => {
  const id = await create();
  later();
  const { selected_offer: offer } = await show(id);
  await buy(id, offer.id);
  await buy(id, offer.id);
  later();
  expect((await show(id)).transactions).toHaveLength(2);
});

test("without the flag InPost pays by itself", async () => {
  const id = await create({ only_choice_of_offer: false });
  later();
  expect((await show(id)).status).toBe("confirmed");
});

test("an offer ends after five minutes and a new shipment can be deleted", async () => {
  const id = await create();
  later(6 * 60_000);
  const { selected_offer: offer } = await show(id);
  expect(offer.status).toBe("expired");
  expect((await buy(id, offer.id)).body.error).toBe("offer_expired");
  const fresh = await create();
  expect((await call("DELETE", `v1/shipments/${fresh}`)).status).toBe(204);
  expect((await call("GET", `v1/shipments/${fresh}`)).status).toBe(404);
});

test("a wrong token, organization or receiver is refused", async () => {
  expect((await call("GET", "v1/organizations/1001", undefined, "other")).status).toBe(401);
  expect((await call("GET", "v1/organizations/1002")).status).toBe(403);
  expect((await call("GET", "v1/organizations/1001")).status).toBe(200);
  const receiver = { ...order().receiver, phone: "+420777000000" };
  const refused = await call("POST", "v1/organizations/1001/shipments", order({ receiver }));
  expect(refused.body).toMatchObject({
    error: "validation_failed",
    details: { phone: ["invalid"] },
  });
  const parcels = order().parcels.map(({ id: _, ...parcel }) => parcel);
  const unnamed = await call("POST", "v1/organizations/1001/shipments", order({ parcels }));
  expect(unnamed.body.details).toEqual({ id: ["required"] });
});

test("the answer to a purchase can be lost after it was made", async () => {
  const id = await create();
  later();
  const { selected_offer: offer } = await show(id);
  await call("POST", "_next/buy", { lose: true });
  expect((await buy(id, offer.id)).status).toBe(502);
  later();
  expect((await show(id)).status).toBe("confirmed");
  await call("POST", "_next/buy", { error: "debt_collection" });
  expect((await buy(id, offer.id)).body.error).toBe("debt_collection");
});

test("cash on delivery needs an insurance of at least the same amount", async () => {
  const pln = (amount: number) => ({ amount, currency: "PLN" });
  const cash = (change: object) => call("POST", "v1/organizations/1001/shipments", order(change));
  expect((await cash({ cod: pln(113.9) })).body.details).toHaveProperty("insurance");
  const taken = await cash({ cod: pln(113.9), insurance: pln(113.9) });
  expect(taken.body).toMatchObject({ cod: pln(113.9), insurance: pln(113.9) });
});

test("without a bank account cash on delivery stays unpaid without an offer and can be deleted", async () => {
  await call("POST", "_bank-account", { filled: false });
  const pln = { amount: 10, currency: "PLN" };
  const id = await create({ cod: pln, insurance: pln });
  const plain = await create();
  await call("POST", "_bank-account", {});
  later();
  expect(await show(id)).toMatchObject({ status: "offers_prepared", selected_offer: null });
  expect((await show(plain)).status).toBe("offer_selected");
  expect((await call("DELETE", `v1/shipments/${id}`)).status).toBe(204);
});

test("a parcel can be moved along, a returned one gets a second number", async () => {
  const id = await create({ only_choice_of_offer: false });
  later();
  await call("POST", `_shipments/${id}/status`, { status: "out_for_delivery" });
  expect(await show(id)).toMatchObject({
    status: "out_for_delivery",
    return_tracking_number: null,
  });
  await call("POST", `_shipments/${id}/status`, { status: "returned_to_sender" });
  expect((await show(id)).return_tracking_number).toMatch(/^52/);
});
