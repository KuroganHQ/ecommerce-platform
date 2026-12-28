import { Hono } from "hono";
import { expect, test } from "vitest";
import { paypalRoutes } from "./paypal.ts";

interface Answer {
  error?: string;
  name?: string;
  access_token?: string;
  id?: string;
  webhooks?: object[];
}
interface OrderAnswer {
  id: string;
  status: string;
  details: { issue: string }[];
  purchase_units: { payments?: { captures: { status: string; amount: { value: string } }[] } }[];
}
interface RefundAnswer {
  id: string;
  status: string;
  amount: { value: string };
  details?: { issue: string }[];
  purchase_units: {
    payments?: {
      captures: { id: string; status: string }[];
      refunds?: { custom_id?: string; amount: { value: string } }[];
    };
  }[];
}
const app = new Hono();
paypalRoutes(app);

const token = async (client: string, secret: string) => {
  const res = await app.request("/paypal/v1/oauth2/token", {
    method: "POST",
    headers: {
      authorization: `Basic ${Buffer.from(`${client}:${secret}`).toString("base64")}`,
      "content-type": "application/x-www-form-urlencoded",
    },
    body: "grant_type=client_credentials",
  });
  return { status: res.status, body: (await res.json()) as Answer };
};
const hooks = async (bearer: string, method = "GET", id = "", url?: string) => {
  const body = url && JSON.stringify({ url, event_types: [{ name: "CHECKOUT.ORDER.APPROVED" }] });
  const res = await app.request(`/paypal/v1/notifications/webhooks${id}`, {
    method,
    headers: { authorization: `Bearer ${bearer}`, "content-type": "application/json" },
    ...(body ? { body } : {}),
  });
  return { status: res.status, body: (res.status === 204 ? {} : await res.json()) as Answer };
};
const tokenOf = async (client: string, secret = "right") =>
  (await token(client, secret)).body.access_token ?? "";

test("a wrong secret gets no token, an empty one a token that may not list addresses", async () => {
  const wrong = await token("shop", "f".repeat(32));
  expect([wrong.status, wrong.body.error]).toEqual([401, "invalid_client"]);
  expect((await hooks(await tokenOf("shop", ""))).status).toBe(403);
  expect((await hooks("no-such-token")).status).toBe(401);
  expect(await hooks(await tokenOf("shop"))).toEqual({ status: 200, body: { webhooks: [] } });
});

test("an address is registered once, listed for its app alone and removed", async () => {
  const mine = await tokenOf("one");
  const url = "https://api.shop.example/webhooks/paypal/1/abc";
  const made = await hooks(mine, "POST", "", url);
  expect(made).toMatchObject({ status: 201, body: { url } });
  const again = await hooks(mine, "POST", "", url);
  expect([again.status, again.body.name]).toEqual([400, "WEBHOOK_URL_ALREADY_EXISTS"]);
  expect((await hooks(await tokenOf("two"))).body.webhooks).toEqual([]);
  expect((await hooks(mine)).body.webhooks).toMatchObject([{ id: made.body.id, url }]);
  expect((await hooks(mine, "DELETE", `/${made.body.id}`)).status).toBe(204);
  expect((await hooks(mine, "DELETE", `/${made.body.id}`)).status).toBe(404);
});

test("an app takes ten addresses, and one is full from the start", async () => {
  const mine = await tokenOf("many");
  for (let n = 1; n <= 10; n++)
    expect((await hooks(mine, "POST", "", `https://shop.example/${n}`)).status).toBe(201);
  for (const [bearer, url] of [
    [mine, "https://shop.example/11"],
    [await tokenOf("full-app"), "https://shop.example/1"],
  ] as const) {
    const refused = await hooks(bearer, "POST", "", url);
    expect([refused.status, refused.body.name]).toEqual([400, "WEBHOOK_NUMBER_LIMIT_EXCEEDED"]);
  }
});

test("money moves only by a capture, once, and only after the customer agreed", async () => {
  const bearer = await tokenOf("orders");
  const call = async (method: string, path: string, sent?: object, request = "") => {
    const res = await app.request(`/paypal/v2/checkout/orders${path}`, {
      method,
      headers: { authorization: `Bearer ${bearer}`, "paypal-request-id": request },
      ...(sent ? { body: JSON.stringify(sent) } : {}),
    });
    return { status: res.status, body: (await res.json()) as OrderAnswer };
  };
  const agree = async (id: string, does: string) => {
    const body = new URLSearchParams({ does });
    const page = `/paypal/checkoutnow?token=${id}`;
    return (await app.request(page, { method: "POST", body })).headers.get("location");
  };
  const order = (value: string, currency_code = "EUR") => ({
    purchase_units: [{ amount: { currency_code, value } }],
    payment_source: {
      paypal: {
        experience_context: { return_url: "https://s.test/o/1", cancel_url: "https://s.test/o/1" },
      },
    },
  });
  expect((await call("POST", "", order("5.00", "HUF"), "h")).status).toBe(422);
  const made = await call("POST", "", order("5.00"), "a");
  const again = await call("POST", "", order("6.00"), "a");
  expect([made.status, again.status, again.body]).toEqual([201, 200, made.body]);
  const { id } = made.body;
  const issue = async (at: string) =>
    (await call("POST", `/${at}/capture`, {})).body.details[0]?.issue;
  expect(await issue(id)).toBe("ORDER_NOT_APPROVED");
  expect(await agree(id, "leave")).toBe(`https://s.test/o/1?token=${id}`);
  expect(await agree(id, "pay")).toContain(`token=${id}&PayerID=`);
  expect((await call("GET", `/${id}`)).body.status).toBe("APPROVED");
  const taken = await call("POST", `/${id}/capture`, {});
  const capture = taken.body.purchase_units[0]?.payments?.captures[0];
  expect([taken.status, capture?.status, capture?.amount.value]).toEqual([
    201,
    "COMPLETED",
    "5.00",
  ]);
  expect(await issue(id)).toBe("ORDER_ALREADY_CAPTURED");
  const refused = (await call("POST", "", order("5.00"), "b")).body.id;
  await agree(refused, "decline");
  expect(await issue(refused)).toBe("INSTRUMENT_DECLINED");
  expect((await call("GET", `/${refused}`)).body.status).toBe("APPROVED");

  const held = (await call("POST", "", order("5.00"), "c")).body.id;
  const control = (body: object) =>
    app.request(`/paypal/_orders/${held}`, { method: "POST", body: JSON.stringify(body) });
  await control({ agrees: "hold" });
  const stateOf = async () =>
    (await call("GET", `/${held}`)).body.purchase_units[0]?.payments?.captures[0]?.status;
  expect(await stateOf()).toBeUndefined();
  await call("POST", `/${held}/capture`, {});
  expect(await stateOf()).toBe("PENDING");
  await control({ ends: "COMPLETED" });
  expect(await stateOf()).toBe("COMPLETED");
});

test("a refund: once for each number, in parts, never more than is left", async () => {
  const bearer = await tokenOf("refunds");
  const call = async (method: string, path: string, sent?: object, request = "") => {
    const res = await app.request(`/paypal/v2/${path}`, {
      method,
      headers: { authorization: `Bearer ${bearer}`, "paypal-request-id": request },
      ...(sent ? { body: JSON.stringify(sent) } : {}),
    });
    return { status: res.status, body: (await res.json()) as RefundAnswer };
  };
  const back = { return_url: "https://s.test/o/1", cancel_url: "https://s.test/o/1" };
  const { id } = (
    await call("POST", "checkout/orders", {
      purchase_units: [{ amount: { currency_code: "EUR", value: "5.00" } }],
      payment_source: { paypal: { experience_context: back } },
    })
  ).body;
  const control = (body: object) =>
    app.request(`/paypal/_orders/${id}`, { method: "POST", body: JSON.stringify(body) });
  await control({ agrees: "pay" });
  await call("POST", `checkout/orders/${id}/capture`, {});
  const payments = async () =>
    (await call("GET", `checkout/orders/${id}`)).body.purchase_units[0]?.payments;
  const capture = (await payments())?.captures[0]?.id ?? "";
  const refund = (value: string, number: string, currency_code = "EUR") =>
    call(
      "POST",
      `payments/captures/${capture}/refund`,
      { amount: { currency_code, value }, custom_id: number },
      number,
    );
  const issue = async (...sent: Parameters<typeof refund>) =>
    (await refund(...sent)).body.details?.[0]?.issue;

  const first = await refund("2.00", "a");
  expect([first.status, first.body.status, first.body.amount.value]).toEqual([
    201,
    "COMPLETED",
    "2.00",
  ]);
  const again = await refund("3.00", "a");
  expect([again.status, again.body.id, again.body.amount.value]).toEqual([
    200,
    first.body.id,
    "2.00",
  ]);
  expect(await issue("1.00", "b", "CZK")).toBe("REFUND_CAPTURE_CURRENCY_MISMATCH");
  expect(await issue("3.01", "c")).toBe("REFUND_AMOUNT_EXCEEDED");
  await control({ refunds: "REFUND_FAILED_INSUFFICIENT_FUNDS" });
  expect(await issue("1.00", "d")).toBe("REFUND_FAILED_INSUFFICIENT_FUNDS");
  await control({ refunds: "PENDING" });
  expect((await refund("1.00", "e")).body.status).toBe("PENDING");
  await control({ refunds: "", refunded_there: "2.00" });
  expect(await issue("0.01", "f")).toBe("CAPTURE_FULLY_REFUNDED");
  const now = await payments();
  expect(now?.captures[0]?.status).toBe("REFUNDED");
  expect(now?.refunds?.map((r) => [r.custom_id, r.amount.value])).toEqual([
    ["a", "2.00"],
    ["e", "1.00"],
    [undefined, "2.00"],
  ]);
  expect((await call("POST", "payments/captures/X/refund", {}, "g")).status).toBe(404);
});
