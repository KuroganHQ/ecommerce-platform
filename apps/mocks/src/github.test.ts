import { createHash, createSign } from "node:crypto";
import { readFileSync } from "node:fs";
import { gunzipSync } from "node:zlib";
import { beforeEach, expect, test, vi } from "vitest";
import { app } from "./app.ts";
import { CLIENT, INSTALLATION, SLUG } from "./github.ts";

const KEY = readFileSync(new URL("../../../fixtures/github/test-key.pem", import.meta.url), "utf8");
const BACK = "http://admin.localhost:8080/themes/github/return";
const REPO = "/github/api/repos/acme-studio/shop-theme";
const part = (v: object) => Buffer.from(JSON.stringify(v)).toString("base64url");

function appJwt(change: object = {}) {
  const now = Math.floor(Date.now() / 1000);
  const claims = { iss: CLIENT, iat: now - 60, exp: now + 540, ...change };
  const signed = `${part({ alg: "RS256", typ: "JWT" })}.${part(claims)}`;
  return `${signed}.${createSign("RSA-SHA256").update(signed).sign(KEY, "base64url")}`;
}
const read = async (res: Response) => (await res.json()) as Record<string, string>;
const json = (method: string, path: string, body: object, token = "") =>
  app.request(path, {
    method,
    headers: { "content-type": "application/json", authorization: `Bearer ${token}` },
    body: JSON.stringify(body),
  });
const install = () =>
  app.request(`/github/apps/${SLUG}/installations/new`, {
    method: "POST",
    body: new URLSearchParams({ state: "s2" }),
  });
const authorize = (challenge: string) => {
  const query = new URLSearchParams({
    client_id: CLIENT,
    redirect_uri: BACK,
    state: "s1",
    code_challenge: challenge,
    code_challenge_method: "S256",
  });
  return app.request(`/github/login/oauth/authorize?${query}`);
};
const redeem = async (code: string, code_verifier: string) =>
  read(
    await app.request("/github/login/oauth/access_token", {
      method: "POST",
      body: new URLSearchParams({
        client_id: CLIENT,
        client_secret: "local-github-secret",
        redirect_uri: BACK,
        code,
        code_verifier,
      }),
    }),
  );
const access = (jwt: string, repository_ids = [9001]) =>
  json(
    "POST",
    `/github/api/app/installations/${INSTALLATION}/access_tokens`,
    { repository_ids },
    jwt,
  );

beforeEach(async () => {
  vi.stubGlobal("fetch", async () => new Response(null, { status: 204 }));
  await app.request("/github/test", { method: "DELETE" });
});

test("a code is good once and only with its verifier", async () => {
  const challenge = createHash("sha256").update("verifier").digest("base64url");
  const codeOf = async () => {
    const to = new URL((await authorize(challenge)).headers.get("location") ?? "");
    expect(to.searchParams.get("state")).toBe("s1");
    return to.searchParams.get("code") ?? "";
  };
  expect(await redeem(await codeOf(), "another")).toEqual({ error: "bad_verification_code" });
  const code = await codeOf();
  const { access_token } = await redeem(code, "verifier");
  expect(await redeem(code, "verifier")).toEqual({ error: "bad_verification_code" });
  const seen = await app.request("/github/api/user/installations", {
    headers: { authorization: `Bearer ${access_token}` },
  });
  expect(await seen.json()).toEqual({ total_count: 0, installations: [] });
});

test("only the app opens a repository, and only where it is installed", async () => {
  expect((await access(appJwt())).status).toBe(404);
  await authorize("x");
  await install();
  expect((await access(appJwt({ exp: Math.floor(Date.now() / 1000) + 3600 }))).status).toBe(401);
  expect((await access(appJwt({ iss: "another" }))).status).toBe(401);
  const opened = await access(appJwt());
  expect(opened.status).toBe(201);
  const { token } = await read(opened);
  const other = await json(
    "POST",
    `${REPO.replace("shop-theme", "second-theme")}/git/blobs`,
    {},
    token,
  );
  expect(other.status).toBe(404);
});

test("a branch only moves forward, and its archive holds its files", async () => {
  await authorize("x");
  await install();
  const { token } = await read(await access(appJwt()));
  const get = (path: string) =>
    app.request(`${REPO}/${path}`, { headers: { authorization: `Bearer ${token}` } });
  expect((await get("commits/heads/main")).status).toBe(409);
  const push = async (files: object) =>
    read(await json("POST", "/github/test/push/acme-studio/shop-theme", { files }));
  const first = await push({ "src/a.ts": "one" });
  const { tree } = (await (await get(`git/commits/${first.sha}`)).json()) as {
    tree: { sha: string };
  };
  const made = await read(
    await json(
      "POST",
      `${REPO}/git/commits`,
      { message: "m", tree: tree.sha, parents: [first.sha] },
      token,
    ),
  );
  const second = await push({ "src/b.ts": "two" });
  expect((await get("commits/heads/nowhere")).status).toBe(422);
  const move = await json("PATCH", `${REPO}/git/refs/heads/main`, { sha: made.sha }, token);
  expect(move.status).toBe(422);
  const seen = await app.request("/github/test/repos/acme-studio/shop-theme");
  expect(await seen.json()).toMatchObject({ branches: { main: { sha: second.sha } } });
  const to = (await get(`tarball/${second.sha}`)).headers.get("location") ?? "";
  const packed = await app.request(new URL(to).pathname);
  const text = gunzipSync(Buffer.from(await packed.arrayBuffer())).toString();
  expect(text).toContain(`acme-studio-shop-theme-${second.sha?.slice(0, 7)}/src/b.ts`);
  expect(text).toContain("two");
});
