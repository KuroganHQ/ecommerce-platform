import { createSign, generateKeyPairSync } from "node:crypto";
import { readFileSync } from "node:fs";
import { beforeEach, expect, test } from "vitest";
import { app } from "./app.ts";
import { ACCOUNT } from "./search-console.ts";

const KEY = readFileSync(
  new URL("../../../fixtures/search-console/test-key.pem", import.meta.url),
  "utf8",
);
const SITE = "https://demo.localhost/";
const base = "/google/webmasters/v3/sites";
const part = (v: object) => Buffer.from(JSON.stringify(v)).toString("base64url");

function assertion(change: object = {}, key = KEY) {
  const now = Math.floor(Date.now() / 1000);
  const claims = {
    iss: ACCOUNT,
    scope: "https://www.googleapis.com/auth/webmasters.readonly",
    aud: "http://mocks:4010/google/service-account/token",
    iat: now,
    exp: now + 600,
    ...change,
  };
  const signed = `${part({ alg: "RS256", typ: "JWT" })}.${part(claims)}`;
  return `${signed}.${createSign("RSA-SHA256").update(signed).sign(key, "base64url")}`;
}

const token = (jwt: string) =>
  app.request("/google/service-account/token", {
    method: "POST",
    body: new URLSearchParams({
      grant_type: "urn:ietf:params:oauth:grant-type:jwt-bearer",
      assertion: jwt,
    }),
  });

let bearer = "";
const site = (name: string) => encodeURIComponent(name);
const query = (body: object, name = SITE) =>
  app.request(`${base}/${site(name)}/searchAnalytics/query`, {
    method: "POST",
    headers: { authorization: `Bearer ${bearer}`, "content-type": "application/json" },
    body: JSON.stringify(body),
  });
const grant = (body: object) =>
  app.request(`/google/test/sites/${site(SITE)}`, {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
const ago = (days: number) =>
  new Date(Date.now() - 8 * 3_600_000 - days * 86_400_000).toISOString().slice(0, 10);
const row = (page: string, q: string, clicks: number) => ({
  page: `${SITE}${page}`,
  query: q,
  clicks,
  impressions: 10,
  position: 9,
});

beforeEach(async () => {
  bearer = ((await (await token(assertion())).json()) as { access_token: string }).access_token;
  await grant({ rows: [row("p/a", "a", 1), row("p/b", "b", 5)] });
});

test("a token needs the right key, account, scope and a short life", async () => {
  const { privateKey } = generateKeyPairSync("rsa", {
    modulusLength: 2048,
    privateKeyEncoding: { type: "pkcs8", format: "pem" },
    publicKeyEncoding: { type: "spki", format: "pem" },
  });
  for (const [jwt, error] of [
    [assertion({}, privateKey), "invalid_grant"],
    ["a.b.c", "invalid_grant"],
    [assertion({ iss: "somebody@else.example" }), "invalid_grant"],
    [assertion({ scope: "https://www.googleapis.com/auth/webmasters" }), "invalid_scope"],
    [assertion({ exp: Math.floor(Date.now() / 1000) + 7200 }), "invalid_grant"],
  ] as const) {
    const res = await token(jwt);
    expect([res.status, ((await res.json()) as { error: string }).error]).toEqual([400, error]);
  }
});

test("a property is read only by a user of it with a token", async () => {
  const get = (name: string, auth = `Bearer ${bearer}`) =>
    app.request(`${base}/${site(name)}`, { headers: { authorization: auth } });
  expect(await (await get(SITE)).json()).toEqual({
    siteUrl: SITE,
    permissionLevel: "siteRestrictedUser",
  });
  expect((await get(SITE, "Bearer x")).status).toBe(401);
  expect((await get("sc-domain:other.example")).status).toBe(403);
  expect((await app.request(base, { headers: { authorization: `Bearer ${bearer}` } })).status).toBe(
    404,
  );
  expect((await query({}, "sc-domain:other.example")).status).toBe(403);
  await grant({ permission: "siteUnverifiedUser" });
  expect((await query({ startDate: ago(3), endDate: ago(3) })).status).toBe(403);
});

test("rows come for finished days only, most clicks first, filtered and in pages", async () => {
  const day = { startDate: ago(3), endDate: ago(3), dimensions: ["page", "query"] };
  const keys = async (body: object) =>
    ((await (await query(body)).json()) as { rows: { keys: string[] }[] }).rows.map(
      (r) => r.keys[1],
    );
  expect(await keys(day)).toEqual(["b", "a"]);
  expect(await keys({ ...day, rowLimit: 1, startRow: 1 })).toEqual(["a"]);
  expect(await keys({ ...day, startDate: ago(1), endDate: ago(1) })).toEqual([]);
  const filter = { dimension: "page", operator: "includingRegex", expression: "/p/a$" };
  expect(await keys({ ...day, dimensionFilterGroups: [{ filters: [filter] }] })).toEqual(["a"]);
  const dates = { startDate: ago(9), endDate: ago(0), dimensions: ["date"], dataState: "all" };
  const answer = (await (await query(dates)).json()) as { metadata: unknown };
  expect(answer.metadata).toEqual({ first_incomplete_date: ago(2) });
  expect((await query({ ...day, rowLimit: 25_001 })).status).toBe(400);
});

test("a refusal for quota says how long to wait and ends", async () => {
  await grant({ refuse: { status: 429, reason: "rateLimitExceeded", retryAfter: 60, times: 1 } });
  const body = { startDate: ago(3), endDate: ago(3) };
  const refused = await query(body);
  expect([refused.status, refused.headers.get("retry-after")]).toEqual([429, "60"]);
  expect((await query(body)).status).toBe(200);
});
