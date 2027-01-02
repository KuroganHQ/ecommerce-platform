import { expect, test } from "vitest";
import { app } from "./app.ts";

const post = async (path: string, form: Record<string, string>) => {
  const body = new URLSearchParams(form);
  return app.request(`/stripe-billing${path}`, { method: "POST", body });
};
type Answer = { id: string; data: unknown; status: string; subscription: string };
const json = async (path: string, form: Record<string, string>) =>
  (await (await post(`/v1${path}`, form)).json()) as Answer;
const read = async (path: string) =>
  (await (await app.request(`/stripe-billing/v1${path}`)).json()) as Answer;

const price = (amount: string) => ({
  product: "commerce_grow",
  unit_amount: amount,
  currency: "czk",
  "recurring[interval]": "month",
  "metadata[plan]": "grow",
  lookup_key: "grow_month_czk",
});

test("a plan is bought, changed and ended, and every end can be read", async () => {
  await json("/products", { id: "commerce_grow", name: "Grow" });
  const old = await json("/prices", price("100000"));
  expect((await post("/v1/prices", price("119000"))).status).toBe(400);
  const current = await json("/prices", { ...price("119000"), transfer_lookup_key: "true" });
  const { data } = await read("/prices?lookup_keys[]=grow_month_czk");
  expect(data).toMatchObject([{ id: current.id, unit_amount: 119000 }]);

  const { id: customer } = await json("/customers", {});
  const ends = String(Math.floor(Date.now() / 1000) + 10 * 86_400);
  const asked = {
    customer,
    "line_items[0][price]": current.id,
    "subscription_data[trial_end]": ends,
    success_url: "http://admin.test/billing?checkout=done",
  };
  const soon = { ...asked, "subscription_data[trial_end]": String(Date.now() / 1000 + 86_400) };
  expect((await post("/v1/checkout/sessions", soon)).status).toBe(400);
  const session = await json("/checkout/sessions", asked);
  const paid = await post(`/pay/${session.id}`, { does: "pay" });
  expect(paid.headers.get("location")).toBe(asked.success_url);
  const { status, subscription } = await read(`/checkout/sessions/${session.id}`);
  expect(status).toBe("complete");
  expect(await read(`/subscriptions/${subscription}`)).toMatchObject({
    customer,
    status: "trialing",
    items: { data: [{ current_period_end: Number(ends) }] },
  });
  expect((await post(`/v1/checkout/sessions/${session.id}/expire`, {})).status).toBe(400);

  const portal = await json("/billing_portal/configurations", {
    "metadata[commerce_plans]": "CZK",
    "features[subscription_update][products][0][prices][]": old.id,
  });
  const visit = await json("/billing_portal/sessions", {
    customer,
    configuration: portal.id,
    return_url: "http://admin.test/billing",
  });
  const shown = await app.request(`/stripe-billing/portal/${visit.id}`);
  expect(await shown.text()).toContain("Change to Grow, 1000 CZK a month");
  await post(`/portal/${visit.id}`, { does: old.id });
  await post(`/portal/${visit.id}`, { does: "end" });
  expect(await read(`/subscriptions/${subscription}`)).toMatchObject({
    status: "canceled",
    items: { data: [{ price: { id: old.id } }] },
  });
});
