import { createHash, createHmac, createVerify, randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { gzipSync } from "node:zlib";
import type { Context, Hono } from "hono";

const SELF = process.env.GITHUB_SELF_URL ?? "http://mocks:4010/github";
const HOOK = process.env.GITHUB_WEBHOOK_URL ?? "http://api:8000/webhooks/github";
export const SLUG = "local-shop-themes";
export const CLIENT = "local-github-client";
const CLIENT_SECRET = "local-github-secret";
export const HOOK_SECRET = "local-github-webhook-secret";
const PUBLIC_KEY = readFileSync(
  new URL("../../../fixtures/github/test-key.pub.pem", import.meta.url),
);
export const INSTALLATION = 7100;
const PROTECTED =
  "Repository rule violations found\n\nChanges must be made through a pull request.";
const CODE_LIFETIME_MS = 600_000;

type Files = Map<string, Buffer>;
interface Commit {
  files: Files;
  parents: string[];
  message: string;
  author: string;
}
interface Repository {
  id: number;
  name: string;
  push: boolean;
  branches: Map<string, string>;
  commits: Map<string, Commit>;
  trees: Map<string, Files>;
  blobs: Map<string, Buffer>;
  protected: boolean;
  statuses: { sha: string; state: string; description: string; target_url: string }[];
  pulls: { number: number; title: string; head: string; base: string; body: string }[];
}

const repositories = new Map<string, Repository>();
const codes = new Map<string, { returnTo: string; challenge?: string; expires: number }>();
const people = new Set<string>();
const installationTokens = new Map<string, number>();
let installed = false;

function repository(id: number, name: string, push = true): Repository {
  const git = { branches: new Map(), commits: new Map(), trees: new Map(), blobs: new Map() };
  return { id, name, push, ...git, protected: false, statuses: [], pulls: [] };
}
function reset() {
  repositories.clear();
  for (const r of [
    repository(9001, "acme-studio/shop-theme"),
    repository(9002, "acme-studio/second-theme"),
    repository(9003, "acme-studio/read-only", false),
  ])
    repositories.set(r.name, r);
  codes.clear();
  installed = false;
}
reset();

const newSha = () => createHash("sha1").update(randomUUID()).digest("hex");
function addTree(r: Repository, files: Files): string {
  const hash = createHash("sha1");
  for (const path of [...files.keys()].sort())
    hash.update(`${path}\0${files.get(path)?.toString("base64")}\0`);
  const sha = hash.digest("hex");
  r.trees.set(sha, files);
  return sha;
}
function addCommit(r: Repository, commit: Commit): string {
  const sha = newSha();
  r.commits.set(sha, commit);
  addTree(r, commit.files);
  return sha;
}
function descends(r: Repository, from: string, to: string): boolean {
  const parents = r.commits.get(from)?.parents ?? [];
  return from === to || parents.some((p) => descends(r, p, to));
}

function tar(files: Files, folder: string): Buffer {
  const parts: Buffer[] = [];
  for (const [path, bytes] of files) {
    const header = Buffer.alloc(512);
    const name = `${folder}/${path}`;
    const cut = name.length > 100 ? name.lastIndexOf("/", 154) : -1;
    header.write(name.slice(cut + 1), 0);
    header.write(cut > 0 ? name.slice(0, cut) : "", 345);
    header.write("0000644\0", 100);
    header.write(`${bytes.length.toString(8).padStart(11, "0")}\0`, 124);
    header.write("00000000000\0", 136);
    header.write("        0ustar\x0000", 148);
    const sum = header.reduce((a, b) => a + b, 0);
    header.write(`${sum.toString(8).padStart(6, "0")}\0 `, 148);
    parts.push(header, bytes, Buffer.alloc((512 - (bytes.length % 512)) % 512));
  }
  return Buffer.concat([...parts, Buffer.alloc(1024)]);
}

const no = (c: Context, status: number, message: string) => c.json({ message }, status as 404);
const bearer = (c: Context) => c.req.header("authorization")?.replace(/^Bearer /, "") ?? "";

function fromTheApp(jwt: string): boolean {
  const [header = "", claims = "", signature = ""] = jwt.split(".");
  try {
    const json = (part: string) => JSON.parse(Buffer.from(part, "base64url").toString());
    const { iss, iat, exp } = json(claims);
    const now = Date.now() / 1000;
    const timely = iat <= now + 5 && exp > now && exp <= now + 600;
    const signed = createVerify("RSA-SHA256").update(`${header}.${claims}`);
    return (
      json(header).alg === "RS256" &&
      iss === CLIENT &&
      timely &&
      signed.verify(PUBLIC_KEY, signature, "base64url")
    );
  } catch {
    return false;
  }
}

function backWithCode(returnTo: string, state: string, challenge?: string, extra = {}) {
  const code = randomUUID();
  codes.set(code, { returnTo, challenge, expires: Date.now() + CODE_LIFETIME_MS });
  const url = new URL(returnTo);
  for (const [k, v] of Object.entries({ code, ...extra, state })) url.searchParams.set(k, `${v}`);
  return url.toString();
}

const escapeHtml = (value: string) => value.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
const page = (title: string, body: string) =>
  `<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>${title}</title><main><h1>${title}</h1>${body}</main></html>`;

export function githubRoutes(app: Hono) {
  let lastReturn = "";
  app.get("/github/login/oauth/authorize", (c) => {
    const returnTo = c.req.query("redirect_uri") ?? "";
    if (c.req.query("client_id") !== CLIENT || !URL.canParse(returnTo))
      return no(c, 404, "Not Found");
    if (c.req.query("code_challenge_method") !== "S256") return no(c, 400, "PKCE expected");
    lastReturn = returnTo;
    return c.redirect(
      backWithCode(returnTo, c.req.query("state") ?? "", c.req.query("code_challenge")),
    );
  });
  app.get(`/github/apps/${SLUG}/installations/new`, (c) => {
    const state = escapeHtml(c.req.query("state") ?? "");
    return c.html(
      page(
        "Install Local shop themes",
        `<p>On acme-studio, all repositories.</p><form method="post"><input type="hidden" name="state" value="${state}"><button>Install &amp; Authorize</button></form>`,
      ),
    );
  });
  app.post(`/github/apps/${SLUG}/installations/new`, async (c) => {
    const form = await c.req.parseBody();
    installed = true;
    const extra = { installation_id: INSTALLATION, setup_action: "install" };
    return c.redirect(backWithCode(lastReturn, String(form.state), undefined, extra), 303);
  });
  app.post("/github/login/oauth/access_token", async (c) => {
    const form = await c.req.parseBody();
    const grant = codes.get(String(form.code));
    codes.delete(String(form.code));
    if (form.client_id !== CLIENT || form.client_secret !== CLIENT_SECRET)
      return c.json({ error: "incorrect_client_credentials" });
    const verifier = String(form.code_verifier ?? "");
    const proof = createHash("sha256").update(verifier).digest("base64url");
    if (
      !grant ||
      grant.expires < Date.now() ||
      grant.returnTo !== form.redirect_uri ||
      (grant.challenge && grant.challenge !== proof)
    )
      return c.json({ error: "bad_verification_code" });
    const access_token = `ghu_${randomUUID()}`;
    people.add(access_token);
    return c.json({ access_token, token_type: "bearer", scope: "" });
  });

  app.get("/github/api/user/installations", (c) => {
    if (!people.has(bearer(c))) return no(c, 401, "Bad credentials");
    const installations = installed ? [{ id: INSTALLATION, suspended_at: null }] : [];
    return c.json({ total_count: installations.length, installations });
  });
  app.get("/github/api/user/installations/:id/repositories", (c) => {
    if (!people.has(bearer(c))) return no(c, 401, "Bad credentials");
    if (!installed || Number(c.req.param("id")) !== INSTALLATION) return no(c, 404, "Not Found");
    const list = [...repositories.values()].map((r) => ({
      id: r.id,
      full_name: r.name,
      default_branch: "main",
      archived: false,
      disabled: false,
      permissions: { admin: r.push, push: r.push, pull: true },
    }));
    return c.json({ total_count: list.length, repositories: list });
  });
  app.post("/github/api/app/installations/:id/access_tokens", async (c) => {
    if (!fromTheApp(bearer(c))) return no(c, 401, "A JSON web token could not be decoded");
    const { repository_ids = [] } = await c.req.json();
    const chosen = [...repositories.values()].find((r) => r.id === repository_ids[0]);
    if (!installed || Number(c.req.param("id")) !== INSTALLATION || !chosen)
      return no(c, 404, "Not Found");
    const token = `ghs_${randomUUID()}`;
    installationTokens.set(token, chosen.id);
    const expires_at = new Date(Date.now() + 3_600_000).toISOString();
    return c.json({ token, expires_at, repositories: [{ full_name: chosen.name }] }, 201);
  });

  const api = "/github/api/repos/:owner/:repo";
  const of = (c: Context) => repositories.get(`${c.req.param("owner")}/${c.req.param("repo")}`);
  app.use(`${api}/*`, async (c, next) => {
    const r = of(c);
    if (!r || installationTokens.get(bearer(c)) !== r.id) return no(c, 404, "Not Found");
    await next();
  });
  const rest = (c: Context, prefix: string) => {
    const path = decodeURIComponent(new URL(c.req.url).pathname);
    return path.slice(path.indexOf(prefix) + prefix.length);
  };
  const known = (c: Context) => of(c) as Repository;

  app.get(`${api}/commits/heads/*`, (c) => {
    const r = known(c);
    if (r.branches.size === 0) return no(c, 409, "Git Repository is empty.");
    const branch = rest(c, "/commits/heads/");
    const sha = r.branches.get(branch);
    const commit = sha && r.commits.get(sha);
    if (!commit) return no(c, 422, `No commit found for SHA: heads/${branch}`);
    const { message, author } = commit;
    const tree = { sha: addTree(r, commit.files) };
    return c.json({ sha, commit: { message, author: { name: author }, tree } });
  });
  app.get(`${api}/tarball/:sha`, (c) => {
    const sha = c.req.param("sha");
    if (!known(c).commits.has(sha)) return no(c, 404, "Not Found");
    return c.redirect(`${SELF}/codeload/${known(c).name}/${sha}?token=${randomUUID()}`, 302);
  });
  app.get("/github/codeload/:owner/:repo/:sha", (c) => {
    const { owner, repo, sha } = c.req.param();
    const files = of(c)?.commits.get(sha)?.files;
    if (!files) return no(c, 404, "Not Found");
    const packed = gzipSync(tar(files, `${owner}-${repo}-${sha.slice(0, 7)}`));
    return c.body(new Uint8Array(packed), 200, { "content-type": "application/x-gzip" });
  });
  app.put(`${api}/contents/:path`, async (c) => {
    const { content, message } = await c.req.json();
    if (known(c).protected) return no(c, 409, PROTECTED);
    const files = new Map([[c.req.param("path"), Buffer.from(content, "base64")]]);
    const sha = addCommit(known(c), { files, parents: [], message, author: SLUG });
    known(c).branches.set("main", sha);
    void announce(known(c), "main", sha);
    return c.json({ commit: { sha } }, 201);
  });
  app.get(`${api}/git/commits/:sha`, (c) => {
    const sha = c.req.param("sha");
    const commit = known(c).commits.get(sha);
    if (!commit) return no(c, 404, "Not Found");
    return c.json({ sha, tree: { sha: addTree(known(c), commit.files) } });
  });
  app.get(`${api}/git/trees/:sha`, (c) => {
    const files = known(c).trees.get(c.req.param("sha"));
    if (!files) return no(c, 404, "Not Found");
    const tree = [...files.keys()].map((path) => ({ path, mode: "100644", type: "blob" }));
    return c.json({ sha: c.req.param("sha"), truncated: false, tree });
  });
  app.post(`${api}/git/blobs`, async (c) => {
    const { content, encoding } = await c.req.json();
    const sha = newSha();
    known(c).blobs.set(sha, Buffer.from(content, encoding === "base64" ? "base64" : "utf8"));
    return c.json({ sha }, 201);
  });
  app.post(`${api}/git/trees`, async (c) => {
    const { base_tree, tree } = await c.req.json();
    const base = known(c).trees.get(base_tree);
    if (!base) return no(c, 422, "base_tree is not a valid tree oid");
    const files = new Map(base);
    for (const entry of tree) {
      const blob = known(c).blobs.get(entry.sha);
      if (typeof entry.content === "string") files.set(entry.path, Buffer.from(entry.content));
      else if (entry.sha === null) files.delete(entry.path);
      else if (blob) files.set(entry.path, blob);
      else return no(c, 422, `tree.sha ${entry.sha} is not a valid blob`);
    }
    return c.json({ sha: addTree(known(c), files) }, 201);
  });
  app.post(`${api}/git/commits`, async (c) => {
    const { message, tree, parents } = await c.req.json();
    const files = known(c).trees.get(tree);
    if (!files) return no(c, 422, "Tree SHA does not exist");
    return c.json({ sha: addCommit(known(c), { files, parents, message, author: SLUG }) }, 201);
  });
  app.patch(`${api}/git/refs/heads/*`, async (c) => {
    const { sha } = await c.req.json();
    const branch = rest(c, "/git/refs/heads/");
    const now = known(c).branches.get(branch);
    if (!now) return no(c, 422, "Reference does not exist");
    if (!descends(known(c), sha, now)) return no(c, 422, "Update is not a fast forward");
    if (known(c).protected) return no(c, 422, PROTECTED);
    known(c).branches.set(branch, sha);
    void announce(known(c), branch, sha);
    return c.json({ ref: `refs/heads/${branch}`, object: { sha } });
  });
  app.post(`${api}/git/refs`, async (c) => {
    const { ref, sha } = await c.req.json();
    const branch = String(ref).replace("refs/heads/", "");
    if (known(c).branches.has(branch)) return no(c, 422, "Reference already exists");
    known(c).branches.set(branch, sha);
    void announce(known(c), branch, sha);
    return c.json({ ref, object: { sha } }, 201);
  });
  app.post(`${api}/pulls`, async (c) => {
    const { title, head, base, body } = await c.req.json();
    const { pulls } = known(c);
    if (pulls.some((p) => p.head === head)) return no(c, 422, "A pull request already exists");
    pulls.push({ number: pulls.length + 1, title, head, base, body });
    return c.json({ number: pulls.length }, 201);
  });
  app.get(`${api}/pulls`, (c) => {
    const head = c.req.query("head")?.split(":")[1];
    return c.json(known(c).pulls.filter((p) => p.head === head));
  });
  app.post(`${api}/statuses/:sha`, async (c) => {
    const { state, description, target_url } = await c.req.json();
    if (String(description).length > 140) return no(c, 422, "Validation Failed");
    known(c).statuses.push({ sha: c.req.param("sha"), state, description, target_url });
    return c.json({ state }, 201);
  });

  async function announce(r: Repository, branch: string, after: string) {
    const body = JSON.stringify({
      ref: `refs/heads/${branch}`,
      after,
      repository: { id: r.id, full_name: r.name },
      installation: { id: INSTALLATION },
    });
    const signature = createHmac("sha256", HOOK_SECRET).update(body).digest("hex");
    const res = await fetch(HOOK, {
      method: "POST",
      body,
      headers: {
        "content-type": "application/json",
        "x-github-event": "push",
        "x-github-delivery": randomUUID(),
        "x-hub-signature-256": `sha256=${signature}`,
      },
    }).catch(() => null);
    return res?.status ?? 0;
  }

  app.post("/github/test/push/:owner/:repo", async (c) => {
    const r = of(c);
    const body = await c.req.json().catch(() => null);
    if (!r || typeof body?.files !== "object") return no(c, 400, "expected {files, message?}");
    const { files, message = "Change", author = "Jana Vývojářka", branch = "main" } = body;
    const parent = r.branches.get(branch);
    const next = new Map(parent ? r.commits.get(parent)?.files : []);
    for (const [path, text] of Object.entries(files)) {
      if (text === null) next.delete(path);
      else next.set(path, Buffer.from(String(text)));
    }
    const commit = { files: next, parents: parent ? [parent] : [], message, author };
    const sha = addCommit(r, commit);
    r.branches.set(branch, sha);
    return c.json({ sha, webhook: await announce(r, branch, sha) });
  });
  app.get("/github/test/repos/:owner/:repo", (c) => {
    const r = of(c);
    if (!r) return no(c, 404, "Not Found");
    const branches = [...r.branches].map(([name, sha]) => {
      const commit = r.commits.get(sha);
      const files = [...(commit?.files ?? [])].map(([p, b]) => [p, b.toString("base64")]);
      return [name, { sha, message: commit?.message, files: Object.fromEntries(files) }];
    });
    const { statuses, pulls } = r;
    return c.json({ branches: Object.fromEntries(branches), statuses, pulls });
  });
  app.put("/github/test/protected/:owner/:repo", async (c) => {
    const r = of(c);
    if (!r) return no(c, 404, "Not Found");
    r.protected = (await c.req.json()).protected === true;
    return c.body(null, 204);
  });
  app.delete("/github/test", (c) => {
    reset();
    return c.body(null, 204);
  });

  app.get("/github/:owner/:repo/*", (c) => {
    if (!of(c)) return no(c, 404, "Not Found");
    const path = rest(c, `/${c.req.param("repo")}/`);
    return c.html(page(escapeHtml(`${known(c).name}: ${path}`), ""));
  });
  app.get("/github/:owner/:repo", (c) => {
    const r = of(c);
    return r ? c.html(page(escapeHtml(r.name), "")) : no(c, 404, "Not Found");
  });
}
