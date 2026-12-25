import { randomUUID } from "node:crypto";
import type { Context, Hono } from "hono";

/**
 * TatraPayPlus stand-in, shapes from the bank's specification 1.6.1 and its documentation at
 * https://developer.tatrabanka.sk. Its sandbox was seen to answer wrong keys and unknown tokens
 * as here, and to take every payment through these states. How it lists the methods of a contract
 * without bank transfers is not documented.
 */
const REFUSED_SECRET = "f".repeat(32);
const WITHOUT_TRANSFERS = "l7cardsonly";
const LIFETIME_S = 86_400;
const MAX_TOKENS = 1_000;
const MAX_PAYMENTS = 10_000;
const PAGE = process.env.TATRAPAY_PAGE_URL ?? "http://mocks.localhost:8080/tatrapay";
/** What each button of the bank's page leaves behind. */
const ENDS = {
  pay: ["AUTH_DONE", "ACCC"],
  refuse: ["AUTH_DONE", "RJCT"],
  wait: ["PAY_METHOD_SELECTED", "PDNG"],
  leave: ["PAY_METHOD_SELECTED", "RCVD"],
} as const;
interface Payment {
  client: string;
  back: string;
  amount: string;
  answer: { authorizationStatus: string; status?: string; selectedPaymentMethod?: string };
}
const payments = new Map<string, Payment>();
const tokens = new Map<string, { expires: number; client: string }>();

const bank = (providerCode: string, swiftCode: string, providerName: string) => ({
  providerCode,
  countryCode: "SK",
  swiftCode,
  providerName,
});
const TRANSFER = {
  supportedCurrency: ["EUR"],
  paymentMethod: "BANK_TRANSFER",
  allowedBankProviders: [
    bank("SLSP", "GIBASKBXXXX", "Slovenská sporiteľňa"),
    bank("CSOB-SK", "CEKOSKBXXXX", "ČSOB SK"),
    bank("TBSK", "TATRSKBXXXX", "Tatra banka"),
  ],
};
const QR = {
  supportedCurrency: ["EUR"],
  paymentMethod: "QR_PAY",
  supportedCountry: ["SK", "CZ"],
};
const CARDS = { supportedCurrency: ["EUR", "USD"], paymentMethod: "CARD_PAY" };

export function tatrapayRoutes(app: Hono) {
  app.post("/tatrapay/auth/oauth/v2/token", async (c) => {
    const form = new URLSearchParams(await c.req.text());
    const client = form.get("client_id");
    if (
      !client ||
      form.get("grant_type") !== "client_credentials" ||
      form.get("scope") !== "TATRAPAYPLUS"
    )
      return c.json({ error: "invalid_request" }, 400);
    if (!form.get("client_secret") || form.get("client_secret") === REFUSED_SECRET)
      return c.json(
        {
          error: "invalid_client",
          error_description: "The given client credentials were not valid",
        },
        401,
      );
    for (const [token, { expires }] of tokens) if (expires <= Date.now()) tokens.delete(token);
    if (tokens.size >= MAX_TOKENS) return c.json({ error: "token storage full" }, 507);
    const token = randomUUID();
    tokens.set(token, { expires: Date.now() + LIFETIME_S * 1000, client });
    return c.json({
      access_token: token,
      token_type: "Bearer",
      expires_in: LIFETIME_S,
      scope: "TATRAPAYPLUS",
    });
  });
  app.get("/tatrapay/v1/payments/methods", (c) => {
    const client = clientOf(c);
    if (!client) return unauthorized(c);
    if (!c.req.header("x-request-id")) return c.json({ errorCode: "ILLEGAL_ARGUMENT" }, 400);
    const paymentMethods = client === WITHOUT_TRANSFERS ? [CARDS] : [TRANSFER, CARDS, QR];
    return c.json({ paymentMethods });
  });

  app.post("/tatrapay/v1/payments", async (c) => {
    const client = clientOf(c);
    if (!client) return unauthorized(c);
    const { basePayment } = (await c.req.json()) as {
      basePayment: { instructedAmount: { amountValue: number; currency: string } };
    };
    const { amountValue, currency } = basePayment.instructedAmount;
    const back = c.req.header("redirect-uri");
    if (!back || !URL.canParse(back)) return refused(c, "ILLEGAL_ARGUMENT", "Invalid Redirect-URI");
    if (!c.req.header("ip-address")) return refused(c, "ILLEGAL_ARGUMENT", "Invalid IP-Address");
    if (!(amountValue > 0) || Number(amountValue.toFixed(2)) !== amountValue)
      return refused(c, "ILLEGAL_ARGUMENT", "Invalid amountValue");
    if (payments.size >= MAX_PAYMENTS) return c.body(null, 503);
    const paymentId = randomUUID();
    const amount = `${amountValue.toFixed(2)} ${currency}`;
    payments.set(paymentId, { client, back, amount, answer: { authorizationStatus: "NEW" } });
    return c.json(
      {
        paymentId,
        tatraPayPlusUrl: `${PAGE}/v1/auth?paymentId=${paymentId}`,
        availablePaymentMethods: [
          { paymentMethod: "BANK_TRANSFER", isAvailable: client !== WITHOUT_TRANSFERS },
        ],
      },
      201,
    );
  });
  app.get("/tatrapay/v1/payments/:id/status", (c) => {
    if (!clientOf(c)) return unauthorized(c);
    const payment = ownPayment(c);
    return payment ? c.json(payment.answer) : notFound(c);
  });
  app.delete("/tatrapay/v1/payments/:id", (c) => {
    if (!clientOf(c)) return unauthorized(c);
    const payment = ownPayment(c);
    if (!payment) return notFound(c);
    if (payment.answer.authorizationStatus !== "NEW")
      return refused(c, "NOT_ALLOWED_OPER", "Not allowed.");
    payment.answer = { authorizationStatus: "CANCELLED_BY_TPP" };
    return c.body(null, 200);
  });

  app.get("/tatrapay/v1/auth", (c) => {
    const payment = payments.get(c.req.query("paymentId") ?? "");
    if (payment?.answer.authorizationStatus !== "NEW")
      return c.html("<h1>Tatra banka (test)</h1><p>Technical error</p>", 500);
    const button = (does: keyof typeof ENDS, label: string) =>
      `<button name="does" value="${does}">${label}</button> `;
    return c.html(
      `<!doctype html><html lang="en"><title>Tatra banka (test)</title><h1>Tatra banka (test)</h1><p>${payment.amount}</p>
<form method="post">${button("pay", "Pay")}${button("refuse", "Refuse")}${button("wait", "Pay, the money comes later")}${button("leave", "Choose a bank and leave")}</form></html>`,
    );
  });
  /** Also moves on a payment whose page is closed, as the customer's bank would. */
  app.post("/tatrapay/v1/auth", async (c) => {
    const paymentId = c.req.query("paymentId") ?? "";
    const payment = payments.get(paymentId);
    const does = new URLSearchParams(await c.req.text()).get("does") ?? "";
    if (!payment || !Object.hasOwn(ENDS, does)) return c.notFound();
    const [authorizationStatus, status] = ENDS[does as keyof typeof ENDS];
    const selectedPaymentMethod = "BANK_TRANSFER";
    payment.answer = { authorizationStatus, status, selectedPaymentMethod };
    const back = new URLSearchParams({ paymentId, paymentMethod: selectedPaymentMethod });
    return c.redirect(`${payment.back}?${back}`, 303);
  });
}

const refused = (
  c: Context,
  errorCode: string,
  errorDescription: string,
  status: 400 | 401 = 400,
) => c.json({ errorCode, errorDescription }, status);
const unauthorized = (c: Context) =>
  refused(c, "TOKEN_INVALID", "The token expired or is invalid", 401);
const notFound = (c: Context) => refused(c, "PAYMENT_NOT_FOUND", "Payment not found.");

function ownPayment(c: Context) {
  const payment = payments.get(c.req.param("id") ?? "");
  return payment?.client === clientOf(c) ? payment : undefined;
}

function clientOf(c: Context): string | undefined {
  const token = /^Bearer (\S+)$/i.exec(c.req.header("authorization") ?? "")?.[1];
  const known = tokens.get(token ?? "");
  return known && known.expires > Date.now() ? known.client : undefined;
}
