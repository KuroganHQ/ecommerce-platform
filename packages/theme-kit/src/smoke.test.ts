import { spawn } from "node:child_process";
import { mkdtemp, readdir } from "node:fs/promises";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "vitest";

const SMOKE = fileURLToPath(new URL("./smoke.ts", import.meta.url));
const REASON = "the first category has no purchasable product";

const SIX = ["category", "home", "product"].flatMap((p) => [`${p}-desktop.png`, `${p}-mobile.png`]);

const HIDDEN = "<button hidden>Přidat do košíku</button>";
const BUYABLE = `<button onclick="document.querySelector('dialog').show()">Přidat do košíku</button>
  <dialog aria-label="Košík"><button onclick="location.href = '/_p/checkout/start'">K pokladně</button></dialog>`;

const PAGES: Record<string, string> = {
  "/": '<button>Odmítnout</button><nav aria-label="Kategorie"><a href="/c/x">Trička</a></nav>',
  "/c/x": '<article><a href="/p/y">Tričko</a></article>',
  "/_p/checkout/start": "<h2>Preview</h2>",
};

async function smoke(
  product: string,
  pages = "/,/c/x,/p/y",
  home = PAGES["/"],
  more: string[] = [],
) {
  const server = createServer((req, res) => {
    if (req.url === "/_p/cart") return res.end(JSON.stringify({ total: { formatted: "1 Kč" } }));
    const body = { ...PAGES, "/": home, "/p/y": product }[req.url ?? ""];
    if (body === undefined) return res.destroy();
    res
      .writeHead(200, { "content-type": "text/html; charset=utf-8", "x-edge-subrequests": "1" })
      .end(
        `<!doctype html><html lang="cs"><head><title>Shop</title><link rel="icon" href="data:,"></head><body><main><h1>Shop</h1>${body}</main></body></html>`,
      );
  });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  const shots = await mkdtemp(path.join(tmpdir(), "smoke-"));
  try {
    const args = ["--base", base, "--preview", "--pages", pages, "--shots", shots, ...more];
    const child = spawn(process.execPath, [SMOKE, ...args], { stdio: ["ignore", "pipe", "pipe"] });
    let log = "";
    for (const stream of [child.stdout, child.stderr])
      stream.on("data", (c) => {
        log += c;
      });
    const code = await new Promise((r) => child.on("close", r));
    const taken = (await readdir(shots)).filter((f) => /-(mobile|desktop)\.png$/.test(f)).sort();
    return { code, log, taken };
  } finally {
    server.closeAllConnections();
    server.close();
  }
}

test("a purchase that fails still leaves the six pictures of the pages", {
  timeout: 60_000,
}, async () => {
  const { code, log, taken } = await smoke(HIDDEN);
  expect(code).toBe(1);
  expect(log).toContain(REASON);
  expect(taken).toEqual(SIX);
});

test("a purchase that works passes with the six pictures", { timeout: 60_000 }, async () => {
  const { code, log, taken } = await smoke(BUYABLE);
  expect(code, log).toBe(0);
  expect(log).toContain("smoke: ok");
  expect(taken).toEqual(SIX);
});

test("a home page without categories does not stop the purchase", { timeout: 60_000 }, async () => {
  const { code, log } = await smoke(BUYABLE, undefined, "<button>Odmítnout</button>");
  expect(code, log).toBe(0);
});

test("a shop with nothing to buy is checked on its home page alone", {
  timeout: 60_000,
}, async () => {
  const empty = "<button>Odmítnout</button>";
  const { code, log, taken } = await smoke(BUYABLE, "/", empty, ["--nothing-for-sale"]);
  expect(code, log).toBe(0);
  expect(taken).toEqual(["home-desktop.png", "home-mobile.png"]);

  const broken = `${empty}<script>throw new Error("broken island")</script>`;
  const refused = await smoke(BUYABLE, "/", broken, ["--nothing-for-sale"]);
  expect(refused.code).toBe(1);
  expect(refused.log).toContain("broken island");
});

test("a shop that sells is not let through without a purchase when only its home page is measured", {
  timeout: 60_000,
}, async () => {
  const { code, log } = await smoke(HIDDEN, "/");
  expect(code).toBe(1);
  expect(log).toContain(REASON);
});

test("a picture that cannot be taken does not hide why the purchase failed", {
  timeout: 60_000,
}, async () => {
  const { code, log, taken } = await smoke(HIDDEN, "/,/gone");
  expect(code).toBe(1);
  expect(taken).toContain("home-mobile.png");
  expect(log.trimEnd()).toMatch(new RegExp(`${REASON}$`));
});
