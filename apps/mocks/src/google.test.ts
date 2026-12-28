import { createHash, createPublicKey, createVerify, type JsonWebKey } from "node:crypto";
import { expect, it } from "vitest";
import { app } from "./app.ts";

const VERIFIER = "v".repeat(64);
const RETURN = "http://api.localhost:8080/sign-in/google/return";
const asked = (changes: Record<string, string> = {}) =>
  `/google/o/oauth2/v2/auth?${new URLSearchParams({
    client_id: "local-google-client",
    redirect_uri: RETURN,
    response_type: "code",
    scope: "openid email",
    state: "the-state",
    nonce: "the-nonce",
    code_challenge: createHash("sha256").update(VERIFIER).digest("base64url"),
    code_challenge_method: "S256",
    ...changes,
  })}`;

async function answers(does: string, fields: Record<string, string> = {}) {
  const body = new URLSearchParams({ account: "a", email: "jana@example.test", does, ...fields });
  const res = await app.request(asked(), { method: "POST", body });
  expect(res.status).toBe(303);
  return new URL(res.headers.get("location") ?? "").searchParams;
}

const exchange = (code: string | null, changes: Record<string, string> = {}) =>
  app.request("/google/token", {
    method: "POST",
    body: new URLSearchParams({
      client_id: "local-google-client",
      client_secret: "local-google-secret",
      grant_type: "authorization_code",
      code: code ?? "",
      code_verifier: VERIFIER,
      redirect_uri: RETURN,
      ...changes,
    }),
  });

async function tokenOf(does: string, fields: Record<string, string> = {}) {
  const res = await exchange((await answers(does, fields)).get("code"));
  expect(res.status).toBe(200);
  const { id_token } = (await res.json()) as { id_token: string };
  const [header = "", payload = "", signature = ""] = id_token.split(".");
  const read = (part: string) => JSON.parse(Buffer.from(part, "base64url").toString());
  const certs = await app.request("/google/oauth2/v3/certs");
  const { keys } = (await certs.json()) as { keys: (JsonWebKey & { kid: string })[] };
  const key = keys.find((k) => k.kid === read(header).kid);
  const valid =
    key !== undefined &&
    createVerify("RSA-SHA256")
      .update(`${header}.${payload}`)
      .verify(createPublicKey({ key, format: "jwk" }), signature, "base64url");
  return { kid: read(header).kid as string, claims: read(payload), valid };
}

it("publishes a discovery document that leads to its own page, tokens and keys", async () => {
  const res = await app.request("/google/.well-known/openid-configuration");
  expect(await res.json()).toMatchObject({
    issuer: "http://mocks:4010/google",
    authorization_endpoint: "http://mocks.localhost:8080/google/o/oauth2/v2/auth",
    token_endpoint: "http://mocks:4010/google/token",
    jwks_uri: "http://mocks:4010/google/oauth2/v3/certs",
  });
  expect((await app.request(asked())).status).toBe(200);
});

it("refuses a request Google would refuse", async () => {
  const wrongRequests: Record<string, string>[] = [
    { client_id: "another" },
    { redirect_uri: "nowhere" },
    { scope: "email" },
    { response_type: "token" },
    { code_challenge_method: "plain" },
  ];
  for (const wrong of wrongRequests)
    expect((await app.request(asked(wrong))).status, JSON.stringify(wrong)).toBe(400);
});

it("signs who agreed, and keeps the account when its address changes", async () => {
  const first = await tokenOf("agree");
  expect(first.valid).toBe(true);
  expect(first.claims).toMatchObject({
    iss: "http://mocks:4010/google",
    aud: "local-google-client",
    nonce: "the-nonce",
    email: "jana@example.test",
    email_verified: true,
  });
  const moved = await tokenOf("agree", { email: "new@example.test", unverified: "on" });
  expect(moved.claims).toMatchObject({ sub: first.claims.sub, email_verified: false });
  expect((await tokenOf("agree", { account: "b" })).claims.sub).not.toBe(first.claims.sub);
});

it("gives a token once, for the right verifier, address and client", async () => {
  const code = (await answers("agree")).get("code");
  expect((await exchange(code)).status).toBe(200);
  expect((await exchange(code)).status).toBe(400);
  const wrongExchanges: Record<string, string>[] = [
    { code_verifier: "w".repeat(64) },
    { redirect_uri: "https://x.example/" },
  ];
  for (const wrong of wrongExchanges) {
    const res = await exchange((await answers("agree")).get("code"), wrong);
    expect(await res.json()).toMatchObject({ error: "invalid_grant" });
  }
  expect((await exchange(code, { client_secret: "wrong" })).status).toBe(401);
});

it("answers with a refusal, an outage, a new key and wrong tokens", async () => {
  const refusal = await answers("refuse");
  expect(refusal.get("error")).toBe("access_denied");
  expect(refusal.get("state")).toBe("the-state");
  expect(refusal.has("code")).toBe(false);
  expect((await exchange((await answers("down")).get("code"))).status).toBe(503);

  const before = await tokenOf("agree");
  const after = await tokenOf("new_key");
  expect(after.valid).toBe(true);
  expect(after.kid).not.toBe(before.kid);
  expect((await tokenOf("wrong_key")).valid).toBe(false);
  expect((await tokenOf("wrong_issuer")).claims.iss).toBe("https://issuer.example");
  expect((await tokenOf("wrong_audience")).claims.aud).toBe("another-client");
  expect((await tokenOf("wrong_nonce")).claims.nonce).not.toBe("the-nonce");
  expect((await tokenOf("expired")).claims.exp).toBeLessThan(Date.now() / 1000);
});
