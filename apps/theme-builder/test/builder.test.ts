import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises";
import type http from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { Readable } from "node:stream";
import { fileURLToPath } from "node:url";
import { serve } from "@hono/node-server";
import { packArtifact } from "@platform/theme-kit";
import { describe, expect, test, vi } from "vitest";
import { demux, type SandboxSpec, type StepResult } from "../src/docker.ts";
import {
  type Api,
  type BuildSpec,
  type CheckSpec,
  errorSummary,
  parseResult,
  quickCheck,
  type Report,
  runPipeline,
  safeRead,
} from "../src/pipeline.ts";
import { LABEL_KEY } from "../src/policy.ts";
import { createProxy } from "../src/proxy.ts";
import { createQueue, createServer } from "../src/server.ts";

const THEME = fileURLToPath(new URL("../../../themes/conversion", import.meta.url));
const TOKEN = "builder-token-0123456789abcdef0123456789";

test("demux splits docker's multiplexed log stream", () => {
  const frame = (kind: number, text: string) => {
    const body = Buffer.from(text);
    const head = Buffer.alloc(8);
    head[0] = kind;
    head.writeUInt32BE(body.length, 4);
    return Buffer.concat([head, body]);
  };
  const { stdout, stderr } = demux(
    Buffer.concat([frame(1, "hello "), frame(2, "oops"), frame(1, "world")]),
  );
  expect([stdout, stderr]).toEqual(["hello world", "oops"]);
});

test("errorSummary keeps the error, drops stack frames", () => {
  const log =
    "building...\n12:00 [build] Rendering\nError: NETWORK-PROBE: blocked EAI_AGAIN\n    at probe (x.js:1:1)\n    at y (z.js:2:2)\n  Hint: see docs";
  expect(errorSummary(log)).toBe("Error: NETWORK-PROBE: blocked EAI_AGAIN\n  Hint: see docs");
  expect(errorSummary("a\nb")).toBe("a\nb");
});

test("parseResult takes the last @@result line", () => {
  expect(parseResult('noise\n@@result {"a":1}\nmore\n@@result {"a":2}\n')).toEqual({ a: 2 });
  expect(parseResult("@@result [1]\n")).toBeNull();
  expect(parseResult("@@result {nope\n")).toBeNull();
});

test("safeRead never follows symlinks out of a step's output", async () => {
  const root = await mkdtemp(path.join(tmpdir(), "wp23-out-"));
  const secret = path.join(await mkdtemp(path.join(tmpdir(), "wp23-secret-")), "env");
  await writeFile(secret, "THEME_BUILDER_TOKEN=x");
  await mkdir(path.join(root, "shots"));
  await writeFile(path.join(root, "shots/home-mobile.png"), "png");
  await symlink(secret, path.join(root, "shots/home-desktop.png"));
  await symlink(path.dirname(secret), path.join(root, "linked"));
  expect((await safeRead(root, "shots/home-mobile.png", 10))?.toString()).toBe("png");
  expect(await safeRead(root, "shots/home-mobile.png", 2)).toBeNull();
  expect(await safeRead(root, "shots/home-desktop.png", 100)).toBeNull();
  expect(await safeRead(root, "linked/env", 100)).toBeNull();
  expect(await safeRead(root, "../x", 100)).toBeNull();
});

test("the queue runs one build at a time and ignores duplicates", async () => {
  const order: string[] = [];
  let release: () => void = () => {};
  const gate = new Promise<void>((r) => {
    release = r;
  });
  const q = createQueue(async (_t, rev) => {
    order.push(`start ${rev}`);
    if (rev === "a") await gate;
    order.push(`end ${rev}`);
  });
  expect(q.add("t", "a")).toBe(true);
  expect(q.add("t", "a")).toBe(false);
  expect(q.add("t", "b")).toBe(true);
  expect(q.size).toBe(2);
  release();
  await new Promise((r) => setTimeout(r, 10));
  expect(order).toEqual(["start a", "end a", "start b", "end b"]);
});

test("the full check of a version queued while its fast check ends is not lost", async () => {
  const runs: string[] = [];
  const q = createQueue(async (_t, rev) => {
    runs.push(rev);
    if (runs.length === 1) {
      expect(q.add("t", rev, "full")).toBe(true);
      expect(q.add("t", rev, "full")).toBe(false);
    }
  });
  q.add("t", "a");
  await new Promise((r) => setTimeout(r, 10));
  expect(runs).toEqual(["a", "a"]);
});

test("quick checks run one at a time, beside the build queue", async () => {
  const lane: string[] = [];
  const fetch = createServer({
    token: TOKEN,
    queue: createQueue(() => new Promise(() => {})),
    ready: async () => true,
    quickCheck: async (source) => {
      lane.push(`start ${source}`);
      await new Promise((r) => setTimeout(r, 5));
      lane.push(`end ${source}`);
      if (`${source}` === "b") throw new Error("docker is down");
      return { failures: [`lint: ${source}`], problems: [] };
    },
  });
  const post = (path: string, body: string, auth = `Bearer ${TOKEN}`) =>
    fetch(
      new Request(`http://b${path}`, { method: "POST", headers: { authorization: auth }, body }),
    );
  const ids = { tenant_id: crypto.randomUUID(), revision_id: crypto.randomUUID() };
  expect((await post("/builds", JSON.stringify(ids))).status).toBe(202);
  expect((await post("/quick-checks", "a", "Bearer wrong")).status).toBe(401);
  const answers = await Promise.all(["a", "b", "c"].map((s) => post("/quick-checks", s)));
  expect(answers.map((a) => a.status)).toEqual([200, 500, 200]);
  expect(await answers[2]?.json()).toEqual({ failures: ["lint: c"], problems: [] });
  expect(lane).toEqual(["start a", "end a", "start b", "end b", "start c", "end c"]);
});

test("a quick check whose caller has gone never starts", async () => {
  const lane: string[] = [];
  let release: () => void = () => {};
  const gate = new Promise<void>((r) => {
    release = r;
  });
  const server = serve({
    port: 0,
    hostname: "127.0.0.1",
    fetch: createServer({
      token: TOKEN,
      queue: createQueue(async () => {}),
      ready: async () => true,
      quickCheck: async (source) => {
        lane.push(`${source}`);
        await gate;
        return { failures: [], problems: [] };
      },
    }),
  });
  await new Promise((r) => server.once("listening", r));
  const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}/quick-checks`;
  const post = (body: string, signal?: AbortSignal) =>
    fetch(url, { method: "POST", headers: { authorization: `Bearer ${TOKEN}` }, body, signal });
  try {
    const first = post("first");
    await vi.waitFor(() => expect(lane).toEqual(["first"]));
    const stop = new AbortController();
    const gone = post("gone", stop.signal).catch(() => "gone");
    await new Promise((r) => setTimeout(r, 100));
    stop.abort();
    expect(await gone).toBe("gone");
    await new Promise((r) => setTimeout(r, 100));
    release();
    expect((await first).status).toBe(200);
    expect((await post("next")).status).toBe(200);
    expect(lane).toEqual(["first", "next"]);
  } finally {
    server.close();
  }
});

test("POST /builds needs the builder token and UUIDs", async () => {
  const added: string[] = [];
  const fetch = createServer({
    token: TOKEN,
    queue: { add: (_t: string, r: string) => added.push(r) > 0, size: 0 } as ReturnType<
      typeof createQueue
    >,
    ready: async () => false,
    quickCheck: async () => ({ failures: [], problems: [] }),
  });
  const body = JSON.stringify({
    tenant_id: "0192f000-0000-7000-8000-000000000001",
    revision_id: "0192f000-0000-7000-8000-000000000002",
  });
  const post = (auth: string, b = body) =>
    fetch(
      new Request("http://b/builds", { method: "POST", headers: { authorization: auth }, body: b }),
    );
  expect((await post("Bearer wrong")).status).toBe(401);
  expect((await post(`Bearer ${TOKEN}`, '{"tenant_id":"x","revision_id":"../y"}')).status).toBe(
    400,
  );
  expect((await post(`Bearer ${TOKEN}`)).status).toBe(202);
  expect(added).toEqual(["0192f000-0000-7000-8000-000000000002"]);
  expect((await fetch(new Request("http://b/readyz"))).status).toBe(503);
  expect((await fetch(new Request("http://b/healthz"))).status).toBe(200);
});

describe("sandbox proxy", () => {
  async function start(
    containers: Record<string, { Image: string; Labels: Record<string, string> }>,
  ) {
    const calls: string[] = [];
    const upstream = async (o: { method: string; path: string }) => {
      calls.push(`${o.method} ${o.path}`);
      const m = /^\/containers\/([^/]+)\/json$/.exec(o.path);
      const c = m?.[1] ? containers[m[1]] : undefined;
      const res = Readable.from([
        Buffer.from(JSON.stringify(m ? { Config: c ?? {} } : { ok: true })),
      ]) as unknown as http.IncomingMessage;
      Object.assign(res, {
        statusCode: m && !c ? 404 : 200,
        headers: { "content-type": "application/json" },
      });
      return res;
    };
    const server = createProxy(
      {
        image: "img:local",
        labelKey: LABEL_KEY,
        labelValue: "wp23",
        volume: "vol",
        networks: ["none"],
        maxMemory: 4 * 1024 ** 3,
        maxNanoCpus: 4e9,
        maxPids: 1024,
        maxShm: 1024 ** 3,
      },
      upstream,
      () => {},
    );
    await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
    const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    return { base, calls, close: () => server.close() };
  }

  test("forwards only sandbox calls on sandbox containers", async () => {
    const p = await start({
      mine: { Image: "img:local", Labels: { [LABEL_KEY]: "wp23" } },
      other: { Image: "postgres:17", Labels: { "com.docker.compose.project": "wp20" } },
    });
    try {
      expect(
        (await fetch(`${p.base}/v1.44/containers/mine/start`, { method: "POST" })).status,
      ).toBe(200);
      expect(
        (await fetch(`${p.base}/v1.44/containers/other/kill`, { method: "POST" })).status,
      ).toBe(404);
      expect((await fetch(`${p.base}/v1.44/containers/other`, { method: "DELETE" })).status).toBe(
        404,
      );
      expect((await fetch(`${p.base}/v1.44/containers/mine/exec`, { method: "POST" })).status).toBe(
        403,
      );
      const bad = await fetch(`${p.base}/v1.44/containers/create`, {
        method: "POST",
        body: JSON.stringify({ Image: "img:local", HostConfig: { Privileged: true } }),
      });
      expect(bad.status).toBe(403);
      expect(await bad.text()).toContain("sandbox policy");
      expect(p.calls).toEqual([
        "GET /containers/mine/json",
        "POST /v1.44/containers/mine/start",
        "GET /containers/other/json",
        "GET /containers/other/json",
      ]);
    } finally {
      p.close();
    }
  });
});

describe("pipeline", () => {
  /** A fake API + docker that record what the builder does. */
  async function harness(
    steps: Record<string, (s: SandboxSpec, work: string) => Promise<Partial<StepResult>>>,
    spec: Partial<BuildSpec> = {},
    components: CheckSpec["components"] = [],
  ) {
    const workDir = await mkdtemp(path.join(tmpdir(), "wp23-work-"));
    const statuses: [string, Report][] = [];
    const uploads: string[] = [];
    const revision = "0192f000-0000-7000-8000-000000000009";
    const api: Api = {
      spec: async () => ({
        tenant_id: "t",
        revision_id: revision,
        number: 2,
        change: "fork",
        status: "draft",
        astro_key_hex: "00".repeat(32),
        ...spec,
      }),
      source: async () => Buffer.from("tar.gz"),
      status: async (_t, _r, status, checks) => {
        statuses.push([status, structuredClone(checks)]);
      },
      artifact: async (_t, _r, tar): Promise<CheckSpec> => {
        uploads.push(`artifact ${tar.length > 0}`);
        return {
          artifact_id: "x",
          preview_host: "preview-2--demo.localhost",
          preview_token: "tok",
          home_token: "fullest",
          home_texts: [{ section: "hero", part: "heading", text: "01 Léto" }],
          components,
          pages: ["/"],
          nothing_for_sale: false,
        };
      },
      screenshot: async (_t, _r, name) => {
        uploads.push(`shot ${name}`);
      },
    };
    const specs: SandboxSpec[] = [];
    const docker = {
      run: async (s: SandboxSpec): Promise<StepResult> => {
        specs.push(s);
        const r = await (steps[s.step] ?? (async () => ({})))(s, workDir);
        return { exitCode: 0, timedOut: false, stdout: "", stderr: "", ms: 1, ...r };
      },
    };
    const run = () =>
      runPipeline(
        {
          docker,
          api,
          workDir,
          checkNetwork: "net",
          functionalNetwork: "functional-net",
          proxyHost: "caddy",
          functionalProxyHost: "preview-only",
          lighthouseRuns: 1,
          log: () => {},
        },
        "t",
        revision,
      );
    return { run, statuses, uploads, specs, workDir, revision };
  }

  test("lint violations fail the revision and nothing is handed over", async () => {
    const h = await harness({
      static: async () => ({
        exitCode: 0,
        stdout: `@@result ${JSON.stringify({ violations: [{ file: "src/x.astro", line: 2, rule: "foreign-fetch", message: "fetch to another origin" }], typecheck: null, checks: [] })}`,
      }),
    });
    await h.run();
    const [first, last] = [h.statuses[0], h.statuses.at(-1)];
    expect(first?.[0]).toBe("building");
    expect(last?.[0]).toBe("failed");
    expect(last?.[1].failures).toEqual([
      "lint: src/x.astro:2 foreign-fetch: fetch to another origin",
    ]);
    expect(h.specs.every((s) => s.network === "none")).toBe(true);
    expect(h.uploads).toEqual([]);
  });

  test("a failing build reports its log (e.g. blocked network)", async () => {
    const h = await harness({
      static: async () => ({
        stdout: '@@result {"violations":[],"typecheck":{"ok":true,"ms":1,"log":""},"checks":[]}',
      }),
      build: async () => ({
        exitCode: 1,
        stderr: "TypeError: fetch failed (getaddrinfo EAI_AGAIN example.com)",
      }),
    });
    await h.run();
    const last = h.statuses.at(-1);
    expect(last?.[0]).toBe("failed");
    expect(last?.[1].failures[0]).toContain("EAI_AGAIN");
    expect(h.specs.find((s) => s.step === "build")?.network).toBe("none");
    expect(h.specs.find((s) => s.step === "build")?.env.ASTRO_KEY).toBe(
      Buffer.alloc(32).toString("base64"),
    );
  });

  test("a build whose output is a symlink is refused", async () => {
    const h = await harness({
      static: async () => ({
        stdout: '@@result {"violations":[],"typecheck":{"ok":true,"ms":1,"log":""},"checks":[]}',
      }),
      build: async (s, work) => {
        const out = path.join(work, s.job, "out/build");
        await symlink("/etc", path.join(out, "artifacts"));
        return { stdout: `@@result {"ok":true,"artifact_id":"${"a".repeat(32)}"}` };
      },
    });
    await h.run();
    expect(h.statuses.at(-1)?.[1].failures[0]).toContain("not a plain directory");
    expect(h.uploads).toEqual([]);
  });

  const passedStatic = async () => ({
    stdout:
      '@@result {"violations":[],"typecheck":{"ok":true,"ms":5,"log":""},"checks":["checks/buy.spec.ts"]}',
  });

  /** A real (tiny) Astro-shaped build, packed like the sandbox does. */
  const tinyBuild = async (s: SandboxSpec, work: string) => {
    const dist = path.join(work, `dist-${s.job}`);
    await mkdir(path.join(dist, "server"), { recursive: true });
    await mkdir(path.join(dist, "client/_astro"), { recursive: true });
    await writeFile(path.join(dist, "server/entry.mjs"), "export default {}");
    await writeFile(path.join(dist, "client/_astro/a.js"), "1");
    const m = await packArtifact({
      dist,
      outRoot: path.join(work, s.job, "out/build/artifacts"),
      kind: "theme",
      tokensFile: path.join(THEME, "theme.tokens.json"),
      projectDir: THEME,
    });
    return { stdout: `@@result {"ok":true,"artifact_id":"${m.id}"}` };
  };

  const page = (over: Record<string, unknown> = {}) => ({
    path: "/",
    kind: "home",
    lcpMs: 1100,
    tbtMs: 0,
    cls: 0,
    jsGzip: 20_000,
    jsTransfer: 20_000,
    jsGzipWithRum: 21_000,
    thirdPartyOrigins: [],
    axe: [],
    cspViolations: [],
    missingTexts: [],
    subrequests: 2,
    ...over,
  });

  /** What a completed check step leaves: report, summary, both screenshots of the page. */
  const checkOutput =
    (
      opts: {
        page?: Record<string, unknown>;
        category?: Record<string, unknown>;
        shots?: string[];
        exitCode?: number;
        timings?: Record<string, number>;
        measureMs?: number;
        smokeMs?: number;
      } = {},
    ) =>
    async (s: SandboxSpec, work: string) => {
      const out = path.join(work, s.job, "out/check");
      await writeFile(
        path.join(out, "report.json"),
        JSON.stringify({
          results: [
            page(opts.page),
            ...(opts.category ? [page({ path: "/c/x", kind: "category", ...opts.category })] : []),
          ],
          timings: opts.timings,
        }),
      );
      await writeFile(
        path.join(out, "result.json"),
        JSON.stringify({
          measure: { ok: true, ms: opts.measureMs, log: "" },
          smoke: { ok: true, ms: opts.smokeMs, log: "" },
        }),
      );
      await mkdir(path.join(out, "shots"));
      for (const n of opts.shots ?? ["home-mobile", "home-desktop"])
        await writeFile(path.join(out, `shots/${n}.png`), "png");
      expect(s.env.PREVIEW_COOKIE).toBe("__Host-preview=tok");
      expect(s.env.HOME_COOKIE).toBe("__Host-preview=fullest");
      expect(JSON.parse(s.env.HOME_TEXTS ?? "")).toEqual([
        { section: "hero", part: "heading", text: "01 Léto" },
      ]);
      expect(s.env.THEME_KIT_CHROMIUM_ARGS).toContain("MAP *.localhost caddy");
      return { exitCode: opts.exitCode ?? 0 };
    };

  test("happy path: verified artifact, budgets, smoke, screenshots → ready", async () => {
    const h = await harness({ static: passedStatic, build: tinyBuild, check: checkOutput() });
    await h.run();
    const [status, report] = h.statuses.at(-1) ?? [];
    expect(report?.failures).toEqual([]);
    expect(status).toBe("ready");
    expect(report?.steps.map((s) => `${s.name}:${s.status}`)).toEqual([
      "lint:passed",
      "typecheck:passed",
      "build:passed",
      "budget:passed",
      "smoke:passed",
      "functional:passed",
    ]);
    expect(h.uploads).toEqual(["artifact true", "shot home-mobile", "shot home-desktop"]);
    expect(h.specs.map((s) => [s.step, s.network])).toEqual([
      ["static", "none"],
      ["build", "none"],
      ["check", "net"],
      ["functional", "functional-net"],
    ]);
    // The job directory is gone afterwards.
    await expect(readFile(path.join(h.workDir, h.revision, "in/source.tar.gz"))).rejects.toThrow();
  });

  test("the fast check of an AI version leaves Lighthouse out and never reports ready", async () => {
    const h = await harness(
      {
        static: passedStatic,
        build: tinyBuild,
        check: checkOutput({ page: { lcpMs: null, tbtMs: null, cls: null } }),
      },
      { change: "ai", check_stage: "fast" },
    );
    await h.run();
    const [status, report] = h.statuses.at(-1) ?? [];
    expect(report?.failures).toEqual([]);
    expect(status).toBe("fast_passed");
    expect(h.specs.map((s) => s.step)).toEqual(["static", "build", "check", "functional"]);
    expect(h.specs.find((s) => s.step === "check")?.env.LIGHTHOUSE).toBe("skip");
    expect(report?.steps.find((s) => s.name === "smoke")?.status).toBe("passed");
    expect(report?.steps.find((s) => s.name === "budget")).toMatchObject({
      lighthouse: false,
      pages: [{ path: "/", lcp_ms: null }],
    });
  });

  test("every page of components at their limits is measured and held to the budget", async () => {
    const components = [
      {
        token: "first",
        texts: [{ component: "logo-strip", texts: { heading: "1".repeat(200_000) }, buttons: {} }],
      },
      { token: "second", texts: [] },
    ];
    let handed = "";
    const measured = async (paths: string[], over: Record<string, unknown> = {}) => {
      const h = await harness(
        {
          static: passedStatic,
          build: tinyBuild,
          check: async (s, work) => {
            await checkOutput()(s, work);
            handed = await readFile(path.join(work, s.job, "in/components.json"), "utf8");
            await writeFile(
              path.join(work, s.job, "out/check/report.json"),
              JSON.stringify({
                results: paths.map((p) => page({ path: p, kind: "home", ...over })),
              }),
            );
            return {};
          },
        },
        { change: "ai", check_stage: "fast" },
        components,
      );
      await h.run();
      const check = h.specs.find((s) => s.step === "check");
      return { check, failures: h.statuses.at(-1)?.[1].failures };
    };
    const { check, failures } = await measured(["/", "/#components-1", "/#components-2"]);
    expect(failures).toEqual([]);
    expect(JSON.parse(handed)).toEqual(components);
    expect(check?.mounts).toContainEqual({ target: "/in", subpath: `${check?.job}/in` });
    expect(JSON.stringify(check?.env).length).toBeLessThan(8_000);
    expect((await measured(["/", "/#components-1"])).failures).toEqual([
      "budget: /#components-2 was not measured",
    ]);
    const lost = { missingTexts: ["the component logo-strip does not show heading"] };
    expect((await measured(["/#components-1", "/#components-2", "/"], lost)).failures).toContain(
      "budget /#components-1: the component logo-strip does not show heading (home page with components of the theme at their limits)",
    );
  });

  const fullCheck = (): Partial<BuildSpec> => ({
    change: "ai",
    status: "checking",
    check_stage: "full",
    full_check: {
      preview: {
        artifact_id: "x",
        preview_host: "preview-2--demo.localhost",
        preview_token: "tok",
        home_token: "fullest",
        home_texts: [{ section: "hero", part: "heading", text: "01 Léto" }],
        components: [],
        pages: ["/"],
        nothing_for_sale: false,
      },
      report: {
        pipeline: "full",
        started_at: "2026-12-24T00:00:00.000Z",
        sandbox: {},
        steps: [
          { name: "lint", status: "passed" },
          {
            name: "budget",
            status: "passed",
            ms: 10,
            lighthouse: false,
            pages: [{ path: "/", kind: "home", lcp_ms: null, js_gzip: 20_000, failures: [] }],
          },
        ],
        failures: [],
        screenshots: ["home-mobile", "home-desktop"],
      },
    },
  });
  const speed = (over: Record<string, unknown>) => ({
    jsGzip: null,
    jsGzipWithRum: null,
    subrequests: null,
    ...over,
  });

  test("the full check runs only Lighthouse and completes the fast check's report", async () => {
    const h = await harness({ check: checkOutput({ page: speed({ lcpMs: 1720 }) }) }, fullCheck());
    await h.run();
    expect(h.specs.map((s) => [s.step, s.env.LIGHTHOUSE])).toEqual([["check", "only"]]);
    expect(h.uploads).toEqual([]);
    expect(h.statuses.map(([s]) => s)).toEqual(["ready"]);
    const report = h.statuses[0]?.[1];
    expect(report?.failures).toEqual([]);
    expect(report?.screenshots).toEqual(["home-mobile", "home-desktop"]);
    expect(report?.steps.map((s) => s.name)).toEqual(["lint", "budget"]);
    expect(report?.steps[1]).toMatchObject({
      lighthouse: true,
      pages: [{ path: "/", lcp_ms: 1720, js_gzip: 20_000 }],
    });
  });

  test("the full check measures the pages of the fast one, whatever the shop shows by now", async () => {
    const spec = fullCheck();
    const pages = spec.full_check?.report.steps[1]?.pages as Record<string, unknown>[];
    pages.push({ path: "/p/old", kind: "product", lcp_ms: null, js_gzip: 9000, failures: [] });
    for (const [now, measured, status, failures] of [
      [["/", "/p/new"], ["/", "/p/old"], "ready", []],
      [["/"], ["/"], "failed", ["budget: /p/old was not measured"]],
    ] as const) {
      const h = await harness(
        {
          check: async (s, work) => {
            await checkOutput()(s, work);
            await writeFile(
              path.join(work, s.job, "out/check/report.json"),
              JSON.stringify({ results: measured.map((p) => page(speed({ path: p }))) }),
            );
            return {};
          },
        },
        structuredClone({
          ...spec,
          full_check: spec.full_check && {
            ...spec.full_check,
            preview: { ...spec.full_check.preview, pages: [...now] },
          },
        }),
      );
      await h.run();
      expect(h.specs[0]?.env.PAGES).toBe("/,/p/old");
      expect(h.statuses[0]?.[1].failures).toEqual(failures);
      expect(h.statuses[0]?.[0]).toBe(status);
    }
  });

  test("a full check that is too slow, incomplete or crashed never yields ready", async () => {
    for (const [check, reason] of [
      [checkOutput({ page: speed({ lcpMs: 2400 }) }), "budget /: LCP 2400 ms > 2000"],
      [checkOutput({ page: speed({ lcpMs: null }) }), "budget /: LCP not measured"],
      [checkOutput({ page: speed({ path: "/x" }) }), "budget: / was not measured"],
      [checkOutput({ page: speed({}), exitCode: 1 }), "checks did not complete"],
    ] as const) {
      const h = await harness({ check }, fullCheck());
      await h.run();
      expect(h.statuses[0]?.[0], reason).toBe("failed");
      expect(h.statuses[0]?.[1].failures.join("\n")).toContain(reason);
    }
  });

  test("the quick check runs the static step alone, under the same rules", async () => {
    const violation = { file: "src/x.astro", line: 2, rule: "foreign-fetch", message: "no" };
    const h = await harness({
      static: async () => ({
        stdout: `@@result ${JSON.stringify({ violations: [violation], typecheck: null, checks: [] })}`,
      }),
    });
    await h.run();
    const specs: SandboxSpec[] = [];
    let source = "";
    const checked = await quickCheck(
      {
        workDir: h.workDir,
        docker: {
          run: async (s) => {
            specs.push(s);
            source = await readFile(path.join(h.workDir, s.job, "in/source.tar.gz"), "utf8");
            return { ...(await passedStatic()), exitCode: 0, timedOut: false, stderr: "", ms: 1 };
          },
        },
      },
      Buffer.from("gz"),
    );
    expect([checked, source]).toEqual([{ failures: [], problems: [] }, "gz"]);
    const rules = ({ job, mounts, ...rest }: SandboxSpec) => rest;
    expect(specs.map(rules)).toEqual(h.specs.filter((s) => s.step === "static").map(rules));
    expect(specs[0]?.mounts).toEqual([{ target: "/in", subpath: `${specs[0]?.job}/in` }]);
    await expect(readFile(path.join(h.workDir, specs[0]?.job ?? "", "in"))).rejects.toThrow(
      "ENOENT",
    );
  });

  const problemsOf = async (outcome: object) => {
    const h = await harness({ static: passedStatic });
    const docker = {
      run: async () => ({
        stdout: `@@result ${JSON.stringify(outcome)}`,
        exitCode: 0,
        timedOut: false,
        stderr: "",
        ms: 1,
      }),
    };
    return (await quickCheck({ workDir: h.workDir, docker }, Buffer.from("gz"))).problems;
  };

  test("the quick check names the file and the line of a problem", async () => {
    const color = (text: string) => `\u001b[96m${text}\u001b[0m`;
    const log = [
      "01:44:45 [check] Getting diagnostics for Astro files in /work/theme...",
      `${color("src/components/TrustRow.astro")}:${color("56")}:${color("2")} - ${color("error")}${color(" ts(2304): ")}Cannot find name 'x'.`,
      "",
      "56 {x}",
      `${color("src/lib/zz.ts")}:${color("1")}:${color("7")} - ${color("error")}${color(" ts(2322): ")}Type 'string' is not assignable to type 'number'.`,
      "Result (110 files): ",
      "- 2 errors",
    ].join("\n");
    expect(
      await problemsOf({ violations: [], typecheck: { ok: false, ms: 1, log }, checks: [] }),
    ).toEqual([
      {
        file: "src/components/TrustRow.astro",
        line: 56,
        column: 2,
        message: "ts(2304): Cannot find name 'x'.",
      },
      {
        file: "src/lib/zz.ts",
        line: 1,
        column: 7,
        message: "ts(2322): Type 'string' is not assignable to type 'number'.",
      },
    ]);
    const violations = [
      { file: "src/x.astro", line: 2, rule: "foreign-fetch", message: "no fetch" },
      { file: "src/pages/404.astro", line: 0, rule: "route", message: "required route is missing" },
    ];
    expect(await problemsOf({ violations, typecheck: null, checks: [] })).toEqual([
      { file: "src/x.astro", line: 2, message: "no fetch" },
      { file: "src/pages/404.astro", message: "required route is missing" },
    ]);
  });

  test("a check that fails without naming a file still says why", async () => {
    const crashed = { ok: false, ms: 1, log: "Error: out of memory" };
    expect(await problemsOf({ violations: [], typecheck: crashed, checks: [] })).toEqual([
      { message: "Error: out of memory" },
    ]);
  });

  test("uploads, forks and versions from the old colour form get one run of every gate", async () => {
    for (const change of ["upload", "fork", "tokens"]) {
      const h = await harness(
        { static: passedStatic, build: tinyBuild, check: checkOutput() },
        { change, check_stage: null, full_check: null },
      );
      await h.run();
      const [status, report] = h.statuses.at(-1) ?? [];
      expect([change, status]).toEqual([change, "ready"]);
      expect(h.specs.map((s) => s.step)).toEqual(["static", "build", "check", "functional"]);
      expect(h.specs[2]?.env.LIGHTHOUSE).toBe("run");
      expect(report?.steps.find((s) => s.name === "smoke")?.status).toBe("passed");
    }
  });

  test("static checks and the build run at the same time", async () => {
    let buildStarted: (together: boolean) => void = () => {};
    const together = new Promise<boolean>((r) => {
      buildStarted = r;
    });
    const h = await harness({
      static: async () => {
        setTimeout(() => buildStarted(false), 1000);
        expect(await together, "the build started while the static checks ran").toBe(true);
        return passedStatic();
      },
      build: async (s, work) => {
        buildStarted(true);
        return tinyBuild(s, work);
      },
      check: checkOutput(),
    });
    await h.run();
    expect(h.statuses.at(-1)?.[1].failures).toEqual([]);
    expect(h.statuses.at(-1)?.[0]).toBe("ready");
  });

  test("a good build is never handed over when the static checks fail", async () => {
    const h = await harness({
      static: async () => ({
        stdout:
          '@@result {"violations":[],"typecheck":{"ok":false,"ms":5,"log":"ts(2322)"},"checks":[]}',
      }),
      build: tinyBuild,
      check: checkOutput(),
    });
    await h.run();
    const [status, report] = h.statuses.at(-1) ?? [];
    expect(status).toBe("failed");
    expect(report?.failures).toEqual(["types (astro check): ts(2322)"]);
    expect(report?.artifact_id).toBeUndefined();
    expect(report?.steps.at(-1)).toEqual({ name: "build", status: "skipped", ms: 1 });
    expect(h.uploads).toEqual([]);
    expect(h.specs.map((s) => s.step).sort()).toEqual(["build", "static"]);
  });

  test("the report shows the time of each part", async () => {
    const h = await harness({
      static: passedStatic,
      build: tinyBuild,
      check: checkOutput({
        timings: { browser_ms: 9000, lighthouse_ms: 20_000 },
        measureMs: 30_000,
        smokeMs: 7000,
      }),
    });
    await h.run();
    const steps = h.statuses.at(-1)?.[1].steps ?? [];
    expect(steps.find((s) => s.name === "budget")).toMatchObject({
      ms: 30_000,
      browser_ms: 9000,
      lighthouse_ms: 20_000,
    });
    expect(steps.find((s) => s.name === "smoke")).toMatchObject({ ms: 7000 });
  });

  test("a version that loses a text of a section fails and says on which page", async () => {
    const missingTexts = ["the hero section does not show its heading"];
    const h = await harness({
      static: passedStatic,
      build: tinyBuild,
      check: checkOutput({ page: { missingTexts } }),
    });
    await h.run();
    const [status, report] = h.statuses.at(-1) ?? [];
    expect(status).toBe("failed");
    expect(report?.failures).toEqual([
      "budget /: the hero section does not show its heading (home page with every section at its limits)",
    ]);
    const functional = h.specs.find((s) => s.step === "functional");
    expect(functional?.env).toMatchObject({ PREVIEW_COOKIE: "__Host-preview=tok" });
    expect(functional?.env).not.toHaveProperty("HOME_COOKIE");
  });

  test("a budget failure fails the revision with the numbers", async () => {
    const h = await harness({
      static: passedStatic,
      build: tinyBuild,
      check: checkOutput({ page: { jsGzip: 60_000, jsGzipWithRum: 61_000 } }),
    });
    await h.run();
    const [status, report] = h.statuses.at(-1) ?? [];
    expect(status).toBe("failed");
    expect(report?.failures).toContain(
      "budget /: JS 58.6 kB gz > 35 (home page with every section at its limits)",
    );
  });

  test("a page over the speed target but under the limit passes with a note, the fullest home page without", async () => {
    for (const [lcpMs, target] of [
      [1500, undefined],
      [1720, 1500],
    ]) {
      const h = await harness({
        static: passedStatic,
        build: tinyBuild,
        check: checkOutput({ page: { lcpMs }, category: { lcpMs } }),
      });
      await h.run();
      const [status, report] = h.statuses.at(-1) ?? [];
      expect(status).toBe("ready");
      expect(report?.failures).toEqual([]);
      const budget = report?.steps.find((s) => s.name === "budget");
      const pages = budget?.pages as { lcp_ms: number; missed_lcp_target_ms?: number }[];
      expect(pages.map((p) => [p.lcp_ms, p.missed_lcp_target_ms])).toEqual([
        [lcpMs, undefined],
        [lcpMs, target],
      ]);
    }
  });

  test("an incomplete check step never yields ready", async () => {
    for (const [name, check, reason] of [
      ["crashed after the report", checkOutput({ exitCode: 1 }), "checks did not complete"],
      [
        "missing screenshot",
        checkOutput({ shots: ["home-mobile"] }),
        "screenshots missing: home-desktop",
      ],
      ["other page measured", checkOutput({ page: { path: "/x" } }), "budget: / was not measured"],
    ] as const) {
      const h = await harness({ static: passedStatic, build: tinyBuild, check });
      await h.run();
      const [status, report] = h.statuses.at(-1) ?? [];
      expect(status, name).toBe("failed");
      expect(report?.failures.join("\n"), name).toContain(reason);
    }
  });

  test("special files in the build output are refused before anything is read", async () => {
    const h = await harness({
      static: passedStatic,
      build: async (s, work) => {
        const r = await tinyBuild(s, work);
        const id = /"artifact_id":"([0-9a-f]+)"/.exec(r.stdout)?.[1] ?? "";
        const manifest = path.join(work, s.job, "out/build/artifacts", id, "manifest.json");
        await rm(manifest);
        execFileSync("mkfifo", [manifest]);
        return r;
      },
    });
    await h.run();
    expect(h.statuses.at(-1)?.[1].failures[0]).toContain("special file or link: manifest.json");
    expect(h.uploads).toEqual([]);
  });
});
