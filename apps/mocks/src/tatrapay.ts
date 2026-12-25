import { randomUUID } from "node:crypto";
import type { Context, Hono } from "hono";

/**
 * TatraPayPlus stand-in, shapes from the bank's specification 1.6.1 and its documentation at
 * https://developer.tatrabanka.sk. Its sandbox was seen to answer wrong keys and unknown tokens
 * as here. How it lists the methods of a contract without bank transfers is not documented.
 */
const REFUSED_SECRET = "f".repeat(32);
const WITHOUT_TRANSFERS = "l7cardsonly";
const LIFETIME_S = 86_400;
const MAX_TOKENS = 1_000;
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
    if (!client)
      return c.json(
        { errorCode: "TOKEN_INVALID", errorDescription: "The token expired or is invalid" },
        401,
      );
    if (!c.req.header("x-request-id")) return c.json({ errorCode: "ILLEGAL_ARGUMENT" }, 400);
    const paymentMethods = client === WITHOUT_TRANSFERS ? [CARDS] : [TRANSFER, CARDS, QR];
    return c.json({ paymentMethods });
  });
}

function clientOf(c: Context): string | undefined {
  const token = /^Bearer (\S+)$/i.exec(c.req.header("authorization") ?? "")?.[1];
  const known = tokens.get(token ?? "");
  return known && known.expires > Date.now() ? known.client : undefined;
}
