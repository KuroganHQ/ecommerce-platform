import {
  createHash,
  createSign,
  generateKeyPairSync,
  type KeyObject,
  randomUUID,
} from "node:crypto";
import type { Hono } from "hono";

/**
 * Google's OpenID Connect stand-in for customers signing in, shapes from
 * https://developers.google.com/identity/openid-connect/openid-connect and the live discovery
 * document. The person types the account; the other buttons answer the way Google never should.
 */
const ISSUER = process.env.GOOGLE_ISSUER_URL ?? "http://mocks:4010/google";
const PAGE = process.env.GOOGLE_PAGE_URL ?? "http://mocks.localhost:8080/google";
const CLIENT = process.env.GOOGLE_CLIENT_ID ?? "local-google-client";
const SECRET = process.env.GOOGLE_CLIENT_SECRET ?? "local-google-secret";
const CODE_LIFETIME_MS = 60_000;
const MAX_CODES = 1_000;
const SLOW_MS = 20_000;

const ENDS = {
  agree: "Continue",
  refuse: "Cancel",
  new_key: "Continue, signed with a new key",
  down: "Continue, then the token endpoint fails",
  slow: "Continue, then the token endpoint hangs",
  wrong_issuer: "Continue, token of another issuer",
  wrong_audience: "Continue, token for another client",
  wrong_nonce: "Continue, token of another attempt",
  wrong_key: "Continue, token with a foreign signature",
  expired: "Continue, expired token",
} as const;
type End = keyof typeof ENDS;
const isEnd = (value: string): value is End => Object.hasOwn(ENDS, value);

interface Key {
  kid: string;
  privateKey: KeyObject;
  publicKey: KeyObject;
}
const newKey = (): Key => ({
  kid: randomUUID().replaceAll("-", ""),
  ...generateKeyPairSync("rsa", { modulusLength: 2048 }),
});
let current = newKey();

interface Grant {
  end: End;
  idToken: string;
  challenge: string;
  returnTo: string;
  expires: number;
}
const grants = new Map<string, Grant>();

const base64url = (value: unknown) => Buffer.from(JSON.stringify(value)).toString("base64url");

function signed(claims: Record<string, unknown>, key: Key, kid = key.kid) {
  const body = `${base64url({ alg: "RS256", kid, typ: "JWT" })}.${base64url(claims)}`;
  return `${body}.${createSign("RSA-SHA256").update(body).sign(key.privateKey, "base64url")}`;
}

const subjectOf = (account: string) =>
  BigInt(`0x${createHash("sha256").update(account).digest("hex").slice(0, 16)}`).toString();

const escapeHtml = (value: string) => value.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

function askedIn(query: URLSearchParams) {
  const get = (name: string) => query.get(name) ?? "";
  const scopes = get("scope").split(" ");
  if (get("client_id") !== CLIENT) return "invalid_client";
  if (!URL.canParse(get("redirect_uri"))) return "redirect_uri_mismatch";
  if (get("response_type") !== "code" || !scopes.includes("openid") || !get("nonce"))
    return "invalid_request";
  if (get("code_challenge_method") !== "S256" || !get("code_challenge")) return "invalid_request";
  return {
    returnTo: get("redirect_uri"),
    state: get("state"),
    nonce: get("nonce"),
    challenge: get("code_challenge"),
  };
}

export function googleRoutes(app: Hono) {
  app.get("/google/.well-known/openid-configuration", (c) =>
    c.json({
      issuer: ISSUER,
      authorization_endpoint: `${PAGE}/o/oauth2/v2/auth`,
      token_endpoint: `${ISSUER}/token`,
      jwks_uri: `${ISSUER}/oauth2/v3/certs`,
      response_types_supported: ["code"],
      subject_types_supported: ["public"],
      id_token_signing_alg_values_supported: ["RS256"],
      scopes_supported: ["openid", "email", "profile"],
      token_endpoint_auth_methods_supported: ["client_secret_post", "client_secret_basic"],
      code_challenge_methods_supported: ["plain", "S256"],
      authorization_response_iss_parameter_supported: true,
    }),
  );

  app.get("/google/oauth2/v3/certs", (c) =>
    c.json({
      keys: [
        {
          ...current.publicKey.export({ format: "jwk" }),
          alg: "RS256",
          use: "sig",
          kid: current.kid,
        },
      ],
    }),
  );

  app.get("/google/o/oauth2/v2/auth", (c) => {
    const asked = askedIn(new URL(c.req.url).searchParams);
    if (typeof asked === "string") return c.html(`<h1>Error 400: ${asked}</h1>`, 400);
    const buttons = Object.entries(ENDS)
      .map(([does, label]) => `<p><button name="does" value="${does}">${label}</button></p>`)
      .join("\n");
    return c.html(`<!doctype html><html lang="en"><meta name="viewport" content="width=device-width"><title>Google (test)</title>
<h1>Google (test)</h1><p>Return address: ${escapeHtml(asked.returnTo)}</p>
<form method="post">
<p><label>Account <input name="account" value="account-1"></label></p>
<p><label>Email <input name="email" type="email"></label></p>
<p><label><input name="unverified" type="checkbox"> The address is not verified</label></p>
${buttons}
</form></html>`);
  });

  app.post("/google/o/oauth2/v2/auth", async (c) => {
    const asked = askedIn(new URL(c.req.url).searchParams);
    if (typeof asked === "string") return c.html(`<h1>Error 400: ${asked}</h1>`, 400);
    const form = new URLSearchParams(await c.req.text());
    const does = form.get("does") ?? "";
    if (!isEnd(does)) return c.notFound();
    const back = new URL(asked.returnTo);
    back.searchParams.set("state", asked.state);
    if (does === "refuse") {
      back.searchParams.set("error", "access_denied");
      return c.redirect(back.href, 303);
    }
    for (const [code, { expires }] of grants) if (expires <= Date.now()) grants.delete(code);
    if (grants.size >= MAX_CODES) return c.text("too many codes", 503);
    if (does === "new_key") current = newKey();
    const now = Math.floor(Date.now() / 1000);
    const claims = {
      iss: does === "wrong_issuer" ? "https://issuer.example" : ISSUER,
      azp: CLIENT,
      aud: does === "wrong_audience" ? "another-client" : CLIENT,
      sub: subjectOf(form.get("account") ?? ""),
      email: form.get("email") ?? "",
      email_verified: !form.has("unverified"),
      nonce: does === "wrong_nonce" ? randomUUID() : asked.nonce,
      iat: now,
      exp: does === "expired" ? now - 600 : now + 3600,
    };
    const key = does === "wrong_key" ? newKey() : current;
    const code = `4/${randomUUID()}`;
    grants.set(code, {
      end: does,
      idToken: signed(claims, key, current.kid),
      challenge: asked.challenge,
      returnTo: asked.returnTo,
      expires: Date.now() + CODE_LIFETIME_MS,
    });
    back.searchParams.set("iss", ISSUER);
    back.searchParams.set("code", code);
    back.searchParams.set("scope", "email openid");
    return c.redirect(back.href, 303);
  });

  app.post("/google/token", async (c) => {
    const form = new URLSearchParams(await c.req.text());
    if (form.get("client_id") !== CLIENT || form.get("client_secret") !== SECRET)
      return c.json({ error: "invalid_client", error_description: "Unauthorized" }, 401);
    if (form.get("grant_type") !== "authorization_code")
      return c.json({ error: "unsupported_grant_type" }, 400);
    const code = form.get("code") ?? "";
    const grant = grants.get(code);
    grants.delete(code);
    const verifier = createHash("sha256")
      .update(form.get("code_verifier") ?? "")
      .digest("base64url");
    if (
      !grant ||
      grant.expires <= Date.now() ||
      grant.challenge !== verifier ||
      grant.returnTo !== form.get("redirect_uri")
    )
      return c.json({ error: "invalid_grant", error_description: "Bad Request" }, 400);
    if (grant.end === "down") return c.text("Backend Error", 503);
    if (grant.end === "slow") await new Promise((resolve) => setTimeout(resolve, SLOW_MS));
    return c.json({
      access_token: `ya29.${randomUUID()}`,
      expires_in: 3599,
      scope: "openid https://www.googleapis.com/auth/userinfo.email",
      token_type: "Bearer",
      id_token: grant.idToken,
    });
  });
}
