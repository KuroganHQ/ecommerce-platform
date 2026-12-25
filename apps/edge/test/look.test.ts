import { createHash } from "node:crypto";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterAll, beforeAll, beforeEach, describe, expect, test } from "vitest";
import { ApiEnroller } from "../src/experiments.ts";
import { createGateway, type Gateway } from "../src/gateway.ts";
import { ApiPreviewResolver, CachedResolver, type Site, StaticResolver } from "../src/sites.ts";
import { buildArtifact, checkoutWorker, fakeApi, site } from "./fixtures.ts";

const theme = (version: string) => `
export default {
  async fetch(request, env) {
    const ctx = request.headers.get("x-platform-ctx");
    await env.STOREFRONT.fetch("https://storefront/shop", { headers: { "x-platform-ctx": ctx } });
    return new Response("<!doctype html><html><head><title>${version}</title></head><body>&lt;/head></body></html>", { headers: { "content-type": "text/html" } });
  },
};
`;
const plain = (version: string) =>
  `<!doctype html><html><head><title>${version}</title></head><body>&lt;/head></body></html>`;

const look = (brand: string) => ({
  colors: { brand },
  fonts: { sans: "Arial, Helvetica, sans-serif" },
  radius: { control: "0" },
});
const css = (brand: string) =>
  `:root{--color-brand:${brand};--font-sans:Arial, Helvetica, sans-serif;--radius-control:0;}`;
const EXPERIMENT = "11111111-1111-4111-8111-111111111111";
const PREVIEW = "preview-7--a.localhost";
const IN_ARM = "a".repeat(32);
const IN_CONTROL = "c".repeat(32);
const consented = (subject: string) => ({
  cookie: `__Secure-consent_id=${subject}; consent=analytics; __Secure-consent_exp=1`,
});

describe("a saved look", () => {
  const api = fakeApi();
  const logs: Record<string, unknown>[] = [];
  let one: string;
  let two: string;
  let checkout: string;
  const resolver = new StaticResolver({});
  const cached = new CachedResolver(resolver);
  let gw: Gateway;

  let previewed: unknown = null;
  let previewLookups = 0;
  const enrolled = new Set<string>();
  const upstream = async (req: Request) => {
    const { pathname } = new URL(req.url);
    if (pathname === "/internal/v1/experiments/enrol") {
      const { tenant_id, subject, existing_only } = (await req.json()) as Record<string, string>;
      const visitor = `${tenant_id}|${subject}`;
      if (!existing_only) enrolled.add(visitor);
      const arm = subject === IN_CONTROL ? "control" : "next";
      return Response.json({
        assignment: enrolled.has(visitor) ? { experiment_id: EXPERIMENT, version: 1, arm } : null,
      });
    }
    if (pathname !== "/internal/v1/previews/resolve") return api.fn(req);
    previewLookups++;
    const { locale, ...shown } = site({
      tenant_id: "t-a.localhost",
      shop_host: "a.localhost",
      theme_artifact: two,
      look: previewed,
    });
    return Response.json({
      site: { ...shown, hostname: PREVIEW, default_locale: locale },
      revision_number: 7,
      expires_at: new Date(Date.now() + 3_600_000).toISOString(),
    });
  };
  const preview = async () => {
    const res = await get(PREVIEW, "/", {
      cookie: `__Host-preview=${"a".repeat(32)}.1900000000.${"b".repeat(64)}`,
    });
    expect(res.headers.get("cache-control")).toBe("no-store");
    return res.text();
  };
  const get = (host: string, p = "/", headers: Record<string, string> = {}) =>
    gw.fetch(new Request(`http://${host}${p}`, { headers: { host, ...headers } }));
  const purge = (tenant_id: string) =>
    gw.admin(
      new Request("http://edge/_edge/purge", {
        method: "POST",
        headers: { authorization: "Bearer purge-token-0123456789abcdef" },
        body: JSON.stringify({ tenant_id }),
      }),
    );
  const shop = (host: string, over: Partial<Site>) =>
    resolver.set(
      host,
      site({
        tenant_id: `t-${host}`,
        shop_host: host,
        theme_artifact: one,
        checkout_artifact: checkout,
        ...over,
      }),
    );

  beforeAll(async () => {
    const root = await mkdtemp(path.join(tmpdir(), "shop175-artifacts-"));
    [one, two, checkout] = (
      await Promise.all([
        buildArtifact(root, "theme", theme("one"), { "favicon.svg": "1" }),
        buildArtifact(root, "theme", theme("two"), { "favicon.svg": "2" }),
        buildArtifact(root, "checkout", checkoutWorker, { "_checkout/0123456789abcdef/a.js": "1" }),
      ])
    ).map((a) => a.id) as [string, string, string];
    gw = createGateway({
      artifactRoot: root,
      resolver: cached,
      apiOrigin: "http://api.test",
      mediaOrigin: "http://media.test",
      scheme: "http",
      purgeToken: "purge-token-0123456789abcdef",
      upstream,
      previews: new ApiPreviewResolver("http://api.test", "edge-token", upstream),
      experiments: new ApiEnroller("http://api.test", "service-token", upstream),
      log: (e) => logs.push(e as Record<string, unknown>),
    });
  });
  afterAll(async () => {
    await gw?.dispose();
  });
  beforeEach(() => {
    logs.length = 0;
  });

  test("a page without one keeps its bytes and its CSP, whatever the API sends for none", async () => {
    shop("none.localhost", {});
    shop("null.localhost", { look: null });
    for (const host of ["none.localhost", "null.localhost"]) {
      const res = await get(host);
      expect(await res.text()).toBe(plain("one"));
      expect(res.headers.get("content-security-policy")).not.toContain(":root");
      expect(res.headers.get("content-security-policy")).toMatch(/style-src 'self'[^;]*;/);
    }
  });

  test("is one style in the page that its CSP allows by hash", async () => {
    shop("a.localhost", { look: look("#aa0000") });
    const res = await get("a.localhost");
    const style = `:root${css("#aa0000")}`;
    expect(await res.text()).toBe(
      plain("one").replace("</head>", `<style>${style}</style></head>`),
    );
    const hash = createHash("sha256").update(style).digest("base64");
    const csp = res.headers.get("content-security-policy");
    expect(csp).toMatch(
      new RegExp(`style-src 'self'[^;]*'sha256-${hash.replace(/[+/]/g, "\\$&")}'`),
    );
    expect(csp).not.toMatch(/style-src [^;]*unsafe-inline/);
  });

  test("stays with its shop, its theme version and its preview", async () => {
    shop("a.localhost", { look: look("#aa0000") });
    shop("b.localhost", {});
    await Promise.all([purge("t-a.localhost"), purge("t-b.localhost")]);
    expect(await (await get("a.localhost")).text()).toContain("#aa0000");
    expect(await (await get("b.localhost")).text()).toBe(plain("one"));

    previewed = null;
    expect(await preview()).toBe(plain("two"));

    const live = await get("a.localhost");
    expect(live.headers.get("x-edge-cache")).toBe("HIT");
    expect(await live.text()).toContain("#aa0000");

    shop("a.localhost", { theme_artifact: two });
    await purge("t-a.localhost");
    expect(await (await get("a.localhost")).text()).toBe(plain("two"));
  });

  test("is live after a purge of its shop, which leaves other shops cached", async () => {
    shop("a.localhost", { look: look("#aa0000") });
    shop("b.localhost", {});
    await Promise.all([purge("t-a.localhost"), purge("t-b.localhost")]);
    await Promise.all([get("a.localhost"), get("b.localhost")]);

    shop("a.localhost", { look: look("#00aa00") });
    await purge("t-a.localhost");
    expect(await (await get("a.localhost")).text()).toContain("#00aa00");
    expect((await get("b.localhost")).headers.get("x-edge-cache")).toBe("HIT");
  });

  test("reaches an open preview with the purge of its shop", async () => {
    previewed = look("#aa0000");
    await purge("t-a.localhost");
    expect(await preview()).toContain("#aa0000");

    previewed = look("#00aa00");
    const before = previewLookups;
    await purge("t-b.localhost");
    expect(await preview()).toContain("#aa0000");
    expect(previewLookups).toBe(before);

    await purge("t-a.localhost");
    expect(await preview()).toContain("#00aa00");
  });

  test("a page rendered with an older look is not served for the new one", async () => {
    shop("race.localhost", { look: look("#aa0000") });
    await get("race.localhost");
    shop("race.localhost", { look: look("#00aa00") });
    cached.purge("t-race.localhost");
    expect(await (await get("race.localhost")).text()).toContain("#00aa00");
  });

  test("that is not valid leaves the theme's own values and a log line", async () => {
    for (const bad of [
      look("red;}</style><script>alert(1)</script>"),
      { ...look("#aa0000"), css: "x" },
      { colors: {} },
      ["x"],
    ]) {
      shop("bad.localhost", { look: bad });
      await purge("t-bad.localhost");
      logs.length = 0;
      const res = await get("bad.localhost");
      expect(res.status).toBe(200);
      expect(await res.text()).toBe(plain("one"));
      const tokens = await get("checkout.bad.localhost", "/_p/tokens.css");
      expect(await tokens.text()).toContain("--color-brand:#123456;");
      expect(logs.filter((l) => l.msg === "saved look ignored")).toEqual([
        expect.objectContaining({ level: "error", tenant: "t-bad.localhost" }),
      ]);
    }
  });

  test("each side of a theme test shows its own", async () => {
    const visit = async (over: Partial<Site>, armLook?: unknown) => {
      shop("exp.localhost", {
        ...over,
        experiment: {
          id: EXPERIMENT,
          version: 1,
          name: "x",
          theme_arm: { arm: "next", artifact: two, look: armLook },
        },
      });
      await purge("t-exp.localhost");
      const visitors: Record<string, string>[] = [consented(IN_ARM), {}];
      return Promise.all(
        visitors.map(async (headers) => (await get("exp.localhost", "/", headers)).text()),
      );
    };
    const [arm, control] = await visit({ look: look("#aa0000") });
    expect(arm).toBe(plain("two"));
    expect(control).toContain("#aa0000");
    const [own] = await visit({}, look("#00aa00"));
    expect(own).toContain("<title>two</title><style>:root:root{--color-brand:#00aa00;");
  });

  const running = (theme_arm: NonNullable<Site["experiment"]>["theme_arm"]) => ({
    experiment: { id: EXPERIMENT, version: 1, name: "x", theme_arm },
  });
  const lookTest = () =>
    running({ arm: "next", artifact: one, look: look("#00aa00"), look_test: true });

  test("a tested look is only on the pages of its own visitors, cached or not", async () => {
    shop("test.localhost", lookTest());
    const visitors = [consented(IN_ARM), consented(IN_CONTROL), {}];
    for (const state of ["MISS", "HIT"]) {
      const pages = [];
      for (const v of visitors) pages.push(await get("test.localhost", "/", v));
      expect(pages.map((p) => p.headers.get("x-edge-cache"))).toEqual([state, state, state]);
      expect(await Promise.all(pages.map((p) => p.text()))).toEqual([
        plain("one").replace("</head>", `<style>:root${css("#00aa00")}</style></head>`),
        plain("one"),
        plain("one"),
      ]);
    }
  });

  test("the control keeps the bytes and the CSP of the live look in every kind of test", async () => {
    for (const live of [undefined, look("#aa0000")]) {
      const page = async (over: Partial<Site>) => {
        shop("same.localhost", { look: live, ...over });
        await purge("t-same.localhost");
        const res = await get("same.localhost", "/", consented(IN_CONTROL));
        return [await res.text(), res.headers.get("content-security-policy")];
      };
      const without = await page({});
      expect(await page(running(null))).toEqual(without);
      expect(await page(running({ arm: "next", artifact: two, look: look("#00aa00") }))).toEqual(
        without,
      );
      expect(await page(lookTest())).toEqual(without);
    }
  });

  test("a tested look goes on to the checkout, which brings nobody into the test", async () => {
    shop("pay.localhost", { look: look("#aa0000"), ...lookTest() });
    const checkout = async (subject: string) => {
      const res = await get("checkout.pay.localhost", "/_p/tokens.css", consented(subject));
      return [await res.text(), res.headers.get("cache-control")];
    };
    const [live, tested] = [`${css("#aa0000")}\n`, `${css("#00aa00")}\n`];
    expect(await checkout(IN_ARM)).toEqual([live, "private, no-cache"]);
    const icon = await get("pay.localhost", "/favicon.svg", consented(IN_ARM));
    expect(icon.headers.get("cache-control")).toBe("public, max-age=300");
    expect([...enrolled].filter((v) => v.startsWith("t-pay."))).toEqual([]);

    expect(await (await get("pay.localhost", "/", consented(IN_ARM))).text()).toContain("#00aa00");
    await get("pay.localhost", "/", consented(IN_CONTROL));
    expect(await checkout(IN_ARM)).toEqual([tested, "private, no-cache"]);
    expect(await checkout(IN_CONTROL)).toEqual([live, "private, no-cache"]);
  });

  test("a theme test leaves the checkout as it is", async () => {
    shop("theme.localhost", {
      look: look("#aa0000"),
      ...running({ arm: "next", artifact: two, look: look("#00aa00"), look_test: false }),
    });
    await get("theme.localhost", "/", consented(IN_ARM));
    const res = await get("checkout.theme.localhost", "/_p/tokens.css", consented(IN_ARM));
    expect(await res.text()).toBe(`${css("#aa0000")}\n`);
    expect(res.headers.get("cache-control")).toBe("no-cache");
  });

  test("reaches the checkout at once, and an unchanged one is not sent again", async () => {
    shop("a.localhost", { look: look("#aa0000") });
    await purge("t-a.localhost");
    const first = await get("checkout.a.localhost", "/_p/tokens.css");
    expect(await first.text()).toBe(`${css("#aa0000")}\n`);
    expect(first.headers.get("cache-control")).toBe("no-cache");
    const etag = first.headers.get("etag") ?? "";
    const again = () => get("checkout.a.localhost", "/_p/tokens.css", { "if-none-match": etag });
    expect((await again()).status).toBe(304);

    shop("a.localhost", { look: look("#00aa00") });
    await purge("t-a.localhost");
    const changed = await again();
    expect(changed.status).toBe(200);
    expect(await changed.text()).toBe(`${css("#00aa00")}\n`);
  });
});
