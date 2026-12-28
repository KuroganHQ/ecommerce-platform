import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { runInNewContext } from "node:vm";
import { afterAll, beforeAll, describe, expect, test } from "vitest";
import { createGateway, type Gateway } from "../src/gateway.ts";
import { ApiPreviewResolver, StaticResolver } from "../src/sites.ts";
import { buildArtifact, fakeApi, site } from "./fixtures.ts";

const ADMIN = "http://admin.localhost:8080";
const PREVIEW = "preview-7--a.localhost";
const LIVE = "a.localhost";
const OWN_DOMAIN = "shop.example";
const SCRIPT = "/_p/look-preview.js";
const FRAMED = { "sec-fetch-dest": "iframe" };
const PAGE = "<!doctype html><html><head><title>x</title></head><body></body></html>";
const theme = `export default { fetch: () => new Response(${JSON.stringify(PAGE)}, { headers: { "content-type": "text/html" } }) };`;

describe("colours shown while the merchant types", () => {
  const api = fakeApi();
  let gw: Gateway;

  beforeAll(async () => {
    const root = await mkdtemp(path.join(tmpdir(), "shop197-artifacts-"));
    const artifact = await buildArtifact(root, "theme", theme, { "favicon.svg": "1" });
    const shop = site({ tenant_id: "t-a", shop_host: LIVE, theme_artifact: artifact.id });
    const { locale, ...shown } = shop;
    const upstream = async (req: Request) =>
      new URL(req.url).pathname === "/internal/v1/previews/resolve"
        ? Response.json({
            site: { ...shown, hostname: PREVIEW, default_locale: locale },
            revision_number: 7,
            expires_at: new Date(Date.now() + 3_600_000).toISOString(),
          })
        : api.fn(req);
    gw = createGateway({
      artifactRoot: root,
      resolver: new StaticResolver({ [LIVE]: shop, [OWN_DOMAIN]: shop }),
      apiOrigin: "http://api.test",
      mediaOrigin: "http://media.test",
      scheme: "http",
      purgeToken: "purge-token-0123456789abcdef",
      upstream,
      previews: new ApiPreviewResolver("http://api.test", "edge-token", upstream),
      adminOrigin: ADMIN,
      log: () => {},
    });
  });
  afterAll(async () => {
    await gw?.dispose();
  });

  const get = (host: string, p: string, headers: Record<string, string> = {}) =>
    gw.fetch(
      new Request(`http://${host}${p}`, {
        headers: {
          host,
          cookie: `__Host-preview=${"a".repeat(32)}.1900000000.${"b".repeat(64)}`,
          ...headers,
        },
      }),
    );

  test("the script is in a preview the admin frames", async () => {
    const page = await get(PREVIEW, "/", FRAMED);
    expect(await page.text()).toBe(
      PAGE.replace("</head>", `<script src="${SCRIPT}" async></script></head>`),
    );
    const csp = page.headers.get("content-security-policy");
    expect(csp).toContain("script-src 'self'");
    expect(csp, "no other site can frame it").toContain(`frame-ancestors ${ADMIN};`);
    const script = await get(PREVIEW, SCRIPT);
    expect(script.status).toBe(200);
    expect(script.headers.get("content-type")).toBe("text/javascript; charset=utf-8");
    expect(script.headers.get("cache-control")).toBe("no-store");
  });

  test("a preview in its own tab, which the theme checks measure, keeps its bytes", async () => {
    expect(await (await get(PREVIEW, "/", { "sec-fetch-dest": "document" })).text()).toBe(PAGE);
  });

  test("a live shop never has it, framed or not", async () => {
    for (const host of [LIVE, OWN_DOMAIN]) {
      for (const headers of [FRAMED, { "sec-fetch-dest": "document" }, {}])
        expect(await (await get(host, "/", headers)).text(), host).toBe(PAGE);
      expect((await get(host, SCRIPT)).status, host).toBe(404);
    }
    expect((await get(`checkout.${LIVE}`, SCRIPT)).status).toBe(404);
  });

  test("nothing in the frame leads to another market, another language or the checkout", async () => {
    type Going = { target: unknown; preventDefault: () => void };
    const on: Record<string, (e: Going) => void> = {};
    runInNewContext(await (await get(PREVIEW, SCRIPT)).text(), {
      addEventListener: (type: string, f: (e: Going) => void) => {
        on[type] = f;
      },
      parent: { postMessage: () => {} },
      location: new URL(`http://${PREVIEW}/`),
      URL,
    });
    const goes = (type: "click" | "submit", target: unknown) => {
      let stopped = false;
      on[type]?.({
        target,
        preventDefault: () => {
          stopped = true;
        },
      });
      return !stopped;
    };
    const link = (href?: string) =>
      goes("click", {
        closest: (asked: string) =>
          asked === "a[href]" && href ? new URL(href, `http://${PREVIEW}/`) : null,
      });
    const form = (action: string | null) => goes("submit", { getAttribute: () => action });
    expect(link("/c/tricka")).toBe(true);
    expect(link(), "a button").toBe(true);
    expect(link(`http://${LIVE}/sk`)).toBe(false);
    expect(link("mailto:shop@example.test")).toBe(false);
    expect(link("/_p/checkout/start")).toBe(false);
    expect(form("/search")).toBe(true);
    expect(form(null), "a form without an address").toBe(true);
    expect(form("/_p/checkout/start")).toBe(false);
    expect(form(`http://checkout.${LIVE}/`)).toBe(false);
  });

  test("a page that does not ask to edit, like the colours, reads and sends nothing more", async () => {
    const on: Record<string, ((e: unknown) => void)[]> = {};
    const sent: unknown[] = [];
    const read: unknown[] = [];
    const parent = { postMessage: (data: unknown) => sent.push(data) };
    runInNewContext(await (await get(PREVIEW, SCRIPT)).text(), {
      addEventListener: (type: string, f: (e: unknown) => void) => {
        on[type] = [...(on[type] ?? []), f];
      },
      parent,
      location: new URL(`http://${PREVIEW}/`),
      URL,
      fetch: (address: unknown) => read.push(address),
      document: { documentElement: { style: { setProperty: () => {} } } },
    });
    const data = { type: "look-preview", tokens: { colors: { buy: "#aa0000" } } };
    for (const f of on.message ?? []) f({ origin: ADMIN, source: parent, data });
    let held = false;
    const target = { closest: () => new URL(`http://${PREVIEW}/c/tricka`) };
    for (const f of on.click ?? [])
      f({
        target,
        preventDefault: () => {
          held = true;
        },
      });
    expect(held, "links work").toBe(false);
    expect(Object.keys(on).sort()).toEqual(["click", "message", "submit"]);
    expect(sent, "and says which page it is").toEqual([{ type: "look-preview-ready", path: "/" }]);
    expect(read).toEqual([]);
  });

  test("a text that comes before the page is parsed is shown once it is", async () => {
    const on: Record<string, (e: unknown) => void> = {};
    const parent = { postMessage: () => {} };
    const heading = { childElementCount: 0, textContent: "Nové kúsky" };
    const hero = { querySelector: () => heading, querySelectorAll: () => [] };
    const document = {
      readyState: "loading",
      querySelector: () => (document.readyState === "loading" ? null : { closest: () => hero }),
    };
    runInNewContext(await (await get(PREVIEW, SCRIPT)).text(), {
      addEventListener: (type: string, f: (e: unknown) => void) => {
        on[type] = f;
      },
      parent,
      document,
      location: new URL(`http://${PREVIEW}/`),
      URL,
    });
    const texts = [{ id: "hero", part: "heading", text: "Leto", locale: "sk" }];
    const data = { type: "edit-text", texts, marketLocale: "sk" };
    on.message?.({ origin: ADMIN, source: parent, data });
    expect(heading.textContent).toBe("Nové kúsky");
    document.readyState = "interactive";
    on.DOMContentLoaded?.({});
    expect(heading.textContent).toBe("Leto");
  });

  test("it asks the admin for the values and shows only allowed ones, from the admin's own window only", async () => {
    const set: Record<string, string> = {};
    const asked: unknown[] = [];
    let hear: (e: { origin: string; source: unknown; data: unknown }) => void = () => {};
    const parent = { postMessage: (...sent: unknown[]) => asked.push(sent) };
    runInNewContext(await (await get(PREVIEW, SCRIPT)).text(), {
      addEventListener: (type: string, f: typeof hear) => {
        if (type === "message") hear = f;
      },
      parent,
      location: new URL(`http://${PREVIEW}/c/tricka?color=red`),
      document: {
        documentElement: {
          style: {
            setProperty: (k: string, v: string) => {
              set[k] = v;
            },
          },
        },
      },
    });
    expect(asked).toEqual([[{ type: "look-preview-ready", path: "/c/tricka" }, ADMIN]]);

    const tokens = {
      colors: { buy: "#aa0000", card: "url(//evil.example)", "x;y": "#000000", sale: 1 },
      fonts: { sans: "Arial, Helvetica, sans-serif", display: "x;}" },
      radius: { md: "0.5rem", lg: "1em" },
      other: { z: "#000000" },
    };
    const data = { type: "look-preview", tokens };
    hear({ origin: "https://evil.example", source: parent, data });
    hear({ origin: `http://${PREVIEW}`, source: parent, data });
    hear({ origin: ADMIN, source: {}, data });
    for (const odd of [null, "x", {}, { type: "look-preview" }, { tokens }])
      hear({ origin: ADMIN, source: parent, data: odd });
    expect(set).toEqual({});

    hear({ origin: ADMIN, source: parent, data });
    expect(set).toEqual({
      "--color-buy": "#aa0000",
      "--font-sans": "Arial, Helvetica, sans-serif",
      "--radius-md": "0.5rem",
    });
  });
});
