import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, test, vi } from "vitest";
import { ApiEnroller } from "../src/experiments.ts";
import { createGateway, type Gateway } from "../src/gateway.ts";
import { CachedResolver, type Site, StaticResolver } from "../src/sites.ts";
import { buildArtifact, fakeApi, hostileTheme, site } from "./fixtures.ts";

const PURGE_TOKEN = "purge-token-0123456789abcdef";
const BURST = 20;
const PAGE = "/blog/burst";
const EXPERIMENT = "11111111-1111-4111-8111-111111111111";
const consented = (c: string) =>
  `__Secure-consent_id=${c.repeat(32)}; consent=analytics; __Secure-consent_exp=1`;

describe("concurrent misses (SHOP-258)", () => {
  const api = fakeApi();
  let v1: string;
  let v2: string;
  let resolver: StaticResolver;
  let gw: Gateway;
  let renders: ((answer?: Response) => void)[];
  let held: boolean;

  const upstream = async (req: Request): Promise<Response> => {
    if (req.url.endsWith("/internal/v1/experiments/enrol")) {
      const { subject } = (await req.json()) as { subject: string };
      const arm = subject.startsWith("a") ? "control" : "b";
      return Response.json({ assignment: { experiment_id: EXPERIMENT, version: 1, arm } });
    }
    if (!req.url.endsWith("/storefront/v1/shop")) return api.fn(req);
    const answer = new Promise<Response | undefined>((resolve) => renders.push(resolve));
    if (!held) renders.at(-1)?.();
    return (await answer) ?? api.fn(req);
  };

  const get = (p = PAGE, init: RequestInit = {}, host = "demo.localhost") =>
    gw.fetch(new Request(`http://${host}${p}`, { ...init, headers: { host, ...init.headers } }));
  const burst = (p = PAGE, init: RequestInit = {}) =>
    Array.from({ length: BURST }, () => get(p, init));
  const started = (n: number) => vi.waitFor(() => expect(renders.length).toBe(n), 5000);
  const releaseAll = () => {
    held = false;
    for (const release of renders) release();
  };
  const texts = async (pages: Promise<Response>[]) =>
    Promise.all((await Promise.all(pages)).map((r) => r.text()));

  beforeAll(async () => {
    const root = await mkdtemp(path.join(tmpdir(), "shop258-artifacts-"));
    v1 = (await buildArtifact(root, "theme", hostileTheme("v1"), { "_astro/app.v1.js": "1" })).id;
    v2 = (await buildArtifact(root, "theme", hostileTheme("v2"), { "_astro/app.v2.js": "2" })).id;
    resolver = new StaticResolver({});
    gw = createGateway({
      artifactRoot: root,
      resolver: new CachedResolver(resolver, 0),
      apiOrigin: "http://api.test",
      mediaOrigin: "http://media.test",
      scheme: "http",
      purgeToken: PURGE_TOKEN,
      upstream,
      experiments: new ApiEnroller("http://api.test", "service-token", upstream),
      renderTimeoutMs: 3000,
      log: () => {},
    });
  });

  afterAll(async () => {
    await gw?.dispose();
  });

  beforeEach(async () => {
    renders = [];
    held = false;
    resolver.set("demo.localhost", site({ theme_artifact: v1 }));
    await get("/p/theme-no-store");
    held = true;
  });

  afterEach(async () => {
    releaseAll();
    await purge();
  });

  const purge = () =>
    gw.admin(
      new Request("http://edge/_edge/purge", {
        method: "POST",
        headers: { authorization: `Bearer ${PURGE_TOKEN}` },
        body: JSON.stringify({ all: true }),
      }),
    );

  test("a burst for one cacheable page renders once and everyone gets that page", async () => {
    const pages = burst();
    await started(1);
    releaseAll();
    const bodies = await texts(pages);
    expect(renders.length).toBe(1);
    expect(new Set(bodies).size).toBe(1);
    expect((await Promise.all(pages)).map((r) => r.status)).toEqual(Array(BURST).fill(200));
    expect(await (await get()).text()).toBe(bodies[0]);
  });

  test("a burst on a stale page is served at once and refreshes it once", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      held = false;
      const old = await (await get()).text();
      held = true;
      vi.setSystemTime(Date.now() + 61_000);
      const pages = await Promise.all(burst());
      expect(pages.map((r) => r.headers.get("x-edge-cache"))).toEqual(Array(BURST).fill("STALE"));
      expect(new Set(await Promise.all(pages.map((r) => r.text())))).toEqual(new Set([old]));
      await started(2);
      releaseAll();
      await vi.waitFor(async () => expect((await get()).headers.get("x-edge-cache")).toBe("HIT"));
      expect(await (await get()).text()).not.toBe(old);
      expect(renders.length).toBe(2);
    } finally {
      vi.useRealTimers();
    }
  });

  test.each([
    ["Set-Cookie", { headers: { "set-cookie": "a=1" } }],
    ["Cache-Control: private", { headers: { "cache-control": "private" } }],
    ["Cache-Control: no-store", { headers: { "cache-control": "no-store" } }],
    ["ttl 0", { headers: { "cache-control": "max-age=0" } }],
    ["an error status", { status: 500 }],
    ["a missing page", { status: 404 }],
  ])("%s: nothing is shared and the waiters render side by side", async (_name, answer) => {
    const pages = burst(`${PAGE}?answer=${encodeURIComponent(JSON.stringify(answer))}`);
    await started(1);
    renders[0]?.();
    await started(BURST);
    releaseAll();
    expect(new Set(await texts(pages)).size).toBe(BURST);
  });

  test("a private page model is not shared", async () => {
    const pages = burst();
    await started(1);
    const page = (max_age: number, isPublic: boolean) =>
      Response.json({ cache: { public: isPublic, max_age, tags: [] } });
    renders[0]?.(page(60, false));
    await started(BURST);
    for (const release of renders) release(page(60, false));
    expect(new Set(await texts(pages)).size).toBe(BURST);
  });

  test("a page that turned wrong while it was rendered is not shared", async () => {
    const pages = burst();
    await started(1);
    const page = (valid_until: number) =>
      Response.json({
        cache: {
          public: true,
          max_age: 60,
          tags: [],
          valid_until: new Date(valid_until).toISOString(),
        },
      });
    renders[0]?.(page(Date.now() - 1));
    await started(BURST);
    for (const release of renders) release(page(Date.now() + 60_000));
    const bodies = await texts(pages);
    expect(bodies.slice(1)).not.toContain(bodies[0]);
    expect((await get()).headers.get("x-edge-cache")).toBe("HIT");
  });

  test("tenant, market, host, theme, look and arm each get their own render", async () => {
    const base = { theme_artifact: v1 };
    const experiment = { id: EXPERIMENT, version: 1, name: "test" };
    resolver.set("host.localhost", site(base));
    const pages = [get(PAGE, {}, "host.localhost"), get(PAGE, {}, "host.localhost")];
    await started(1);

    const same = async (over: Partial<Site>, cookie?: string) => {
      resolver.set("demo.localhost", site({ ...base, ...over }));
      const before = renders.length;
      const pair = [0, 1].map(() => get(PAGE, cookie ? { headers: { cookie } } : {}));
      pages.push(...pair);
      await started(before + 1);
    };
    await same({});
    await same({ tenant_id: "t-other" });
    await same({ market_id: "m-sk" });
    await same({ theme_artifact: v2 });
    await same({
      look: { colors: { brand: "#aa0000" }, fonts: { sans: "Arial" }, radius: { control: "0" } },
    });
    await same({ experiment }, consented("a"));
    await same({ experiment }, consented("b"));

    releaseAll();
    const bodies = await texts(pages);
    expect(new Set(bodies).size).toBe(8);
    expect(bodies.length).toBe(16);
  });

  test("requests that bypass the cache neither lead nor wait", async () => {
    const cached = get();
    await started(1);
    const authorized = burst(PAGE, { headers: { authorization: "Bearer x" } });
    await started(1 + BURST);
    expect((await get(PAGE, { method: "POST" })).status).toBe(405);
    const capability = burst(`${PAGE}?token=abc`);
    await started(1 + 2 * BURST);
    releaseAll();
    expect(new Set(await texts([cached, ...authorized, ...capability])).size).toBe(1 + 2 * BURST);
  });

  test("a render from before a purge does not evict the page rendered after it", async () => {
    const before = get();
    await started(1);
    await purge();
    const after = get();
    await started(2);
    renders[1]?.();
    const kept = await (await after).text();
    renders[0]?.();
    await (await before).text();
    held = false;
    const next = await get();
    expect(next.headers.get("x-edge-cache")).toBe("HIT");
    expect(await next.text()).toBe(kept);
  });

  test("a purge during the render: later requests get a new page, which is the one kept", async () => {
    const before = get();
    await started(1);
    await purge();
    const after = burst();
    await started(2);
    renders[0]?.();
    const old = await (await before).text();
    const joined = get();
    releaseAll();
    const bodies = new Set(await texts([...after, joined, get()]));
    expect(bodies.size).toBe(1);
    expect(bodies).not.toContain(old);
    expect(renders.length).toBe(2);
  });

  test("a leader that fails leaves the waiters to render for themselves", async () => {
    const pages = burst();
    await started(1);
    renders[0]?.(new Response(null, { status: 503 }));
    await started(BURST);
    releaseAll();
    const statuses = (await Promise.all(pages)).map((r) => r.status);
    expect(statuses.filter((status) => status === 200).length).toBe(BURST - 1);
  });

  test("a leader that times out leaves the waiters to render for themselves", async () => {
    const pages = burst();
    await started(1);
    await vi.waitFor(() => expect(renders.length).toBe(BURST), 10_000);
    releaseAll();
    const statuses = (await Promise.all(pages)).map((r) => r.status);
    expect(statuses.sort()).toEqual([...Array(BURST - 1).fill(200), 504]);
  });

  test("a leader whose client disconnects still answers the waiters", async () => {
    const client = new AbortController();
    const leader = get(PAGE, { signal: client.signal }).catch(() => null);
    await started(1);
    const pages = burst();
    client.abort();
    releaseAll();
    expect(new Set(await texts(pages)).size).toBe(1);
    await leader;
    expect(renders.length).toBe(1);
  });
});
