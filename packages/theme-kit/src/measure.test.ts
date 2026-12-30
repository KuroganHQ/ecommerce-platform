import { spawn } from "node:child_process";
import { mkdtemp, readFile, writeFile } from "node:fs/promises";
import { createServer, type RequestListener } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "vitest";
import type { PageResult } from "./budget.ts";

const MEASURE = fileURLToPath(new URL("./measure.ts", import.meta.url));

const html = (body: string) =>
  `<!doctype html><html lang="en"><head><title>Shop</title><link rel="icon" href="data:,"></head><body><main><h1>Shop</h1>${body}</main></body></html>`;

async function measure(listener: RequestListener, args: string[]) {
  const server = createServer(listener);
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const out = path.join(await mkdtemp(path.join(tmpdir(), "measure-")), "report.json");
  const base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  try {
    const child = spawn(process.execPath, [MEASURE, "--base", base, "--out", out, ...args], {
      stdio: ["ignore", "pipe", "pipe"],
    });
    let log = "";
    child.stdout.on("data", (c) => {
      log += c;
    });
    child.stderr.on("data", (c) => {
      log += c;
    });
    const code = await new Promise((r) => child.on("close", r));
    const report = JSON.parse(await readFile(out, "utf8").catch(() => "{}")) as {
      results: (PageResult & { lighthouseRuns: unknown[] })[];
      timings: Record<string, number>;
    };
    return { code, log, report };
  } finally {
    server.closeAllConnections();
    server.close();
  }
}

test("the pages are visited at the same time", { timeout: 60_000 }, async () => {
  const waiting = new Map<string, (() => void)[]>();
  let most = 0;
  const release = () => {
    for (const send of [...waiting.values()].flat()) send();
    waiting.clear();
  };
  const { code, log, report } = await measure(
    (req, res) => {
      const url = req.url ?? "";
      const send = () =>
        res
          .writeHead(200, { "content-type": "text/html", "x-edge-subrequests": "1" })
          .end(html("<p>Text</p>"));
      waiting.set(url, [...(waiting.get(url) ?? []), send]);
      most = Math.max(most, waiting.size);
      if (waiting.size === 3) release();
      else setTimeout(release, 1500);
    },
    ["--pages", "/,/c/x,/p/y", "--skip-lighthouse", "--no-fail"],
  );
  expect(code, log).toBe(0);
  expect(most).toBe(3);
  expect(report.results.map((r) => r.path)).toEqual(["/", "/c/x", "/p/y"]);
});

test.each(["three", "", "0", "1.5"])("--runs %j stops the measurement", async (runs) => {
  const { code, log } = await measure((_req, res) => res.end(), ["--runs", runs]);
  expect(code).toBe(1);
  expect(log).toContain("--runs must be a whole number");
});

test("Lighthouse runs once on a fast page and three times on one over a limit", {
  timeout: 120_000,
}, async () => {
  const { code, log, report } = await measure(
    (req, res) => {
      const busy = "const end = performance.now() + 400; while (performance.now() < end);";
      if (req.url === "/busy.js")
        return res.writeHead(200, { "content-type": "text/javascript" }).end(busy);
      const slow = req.url === "/slow" ? '<script src="/busy.js" defer></script>' : "";
      res
        .writeHead(200, { "content-type": "text/html", "x-edge-subrequests": "1" })
        .end(html(`<p>Text</p>${slow}`));
    },
    ["--pages", "/,/slow", "--runs", "3"],
  );
  expect(
    report.results.map((r) => [r.path, r.lighthouseRuns.length]),
    log,
  ).toEqual([
    ["/", 1],
    ["/slow", 3],
  ]);
  expect(code).toBe(1);
  expect(log).toMatch(/\/slow .*FAIL: .*TBT \d+ ms > 150/);
  expect(report.timings.lighthouse_ms).toBeGreaterThan(0);
  expect(report.timings.browser_ms).toBeGreaterThan(0);
});

test("Lighthouse alone opens no other browser and gives a page that is gone no numbers", {
  timeout: 60_000,
}, async () => {
  const { code, log, report } = await measure(
    (req, res) =>
      res
        .writeHead(req.url === "/gone" ? 404 : 200, { "content-type": "text/html" })
        .end(html("<p>Text</p>")),
    ["--pages", "/,/gone", "--runs", "1", "--only-lighthouse", "--no-fail"],
  );
  expect(code, log).toBe(0);
  expect(report.timings.browser_ms).toBeLessThan(20);
  expect(report.results.map((r) => [r.path, typeof r.lcpMs, r.jsGzip])).toEqual([
    ["/", "number", null],
    ["/gone", "object", null],
  ]);
});

test("the home page of its own token is measured and has to show the texts and buttons of its sections", {
  timeout: 60_000,
}, async () => {
  const seen: string[] = [];
  const { code, log, report } = await measure(
    (req, res) => {
      seen.push(`${req.url} ${req.headers.cookie?.split(";")[0]}`);
      res
        .writeHead(200, { "content-type": "text/html; charset=utf-8", "x-edge-subrequests": "1" })
        .end(
          html(`<h2 style="text-transform:uppercase">01 Na
            <em>léto</em></h2><p hidden>02 Pryč</p>
          <a href="/x"><b style="display:block">03 Vy</b><b style="display:block">brat</b></a><p>04 Koupit</p><a href="/y" style="display:none">05 Číst</a>
          <a href="/c/x?limits=1"><img alt="Trička" src="data:,"></a>
          <a href="/c/x">Trička</a><a href="/c/x?limits=2" style="display:none">Trička</a>`),
        );
    },
    [
      ...["--pages", "/,/c/x", "--skip-lighthouse", "--no-fail"],
      ...["--cookie", "preview=own", "--home-cookie", "preview=fullest"],
      "--home-texts",
      JSON.stringify([
        { section: "products", part: "heading", text: "01 Na léto" },
        { section: "blog", part: "heading", text: "02 Pryč" },
        { section: "hero", part: "button", text: "03 Vybrat" },
        { section: "text_picture", part: "button", text: "04 Koupit" },
        { section: "text_picture", part: "button", text: "05 Číst" },
        { section: "hero", part: "links", text: "limits=1" },
        { section: "categories", part: "links", text: "limits=2" },
      ]),
    ],
  );
  expect(code, log).toBe(0);
  expect(report.results.map((r) => [r.path, r.missingTexts])).toEqual([
    [
      "/",
      [
        "the blog section does not show its heading",
        "the text_picture section does not show its button",
        "the categories section does not show its links",
      ],
    ],
    ["/c/x", []],
  ]);
  expect(new Set(seen.filter((s) => /^\/ |^\/c/.test(s)))).toEqual(
    new Set(["/ preview=fullest", "/c/x preview=own"]),
  );
});

test("a component that shows nothing, or not all of its settings, is named", {
  timeout: 60_000,
}, async () => {
  const seen: string[] = [];
  const section = (key: string, inside: string) =>
    `<section data-component="${key}">${inside}</section>`;
  const shown = [
    section(
      "whole",
      `<img alt="1002 Bobr" src="data:,"><a href="/search?limits=1003">1008 Koupit</a>
       <details><summary>?</summary><p>1004  Odpověď</p></details>`,
    ),
    section("half", "<p>1005</p>"),
    section("label", "<b>1009 Koupit</b>"),
    section("empty", "<ul></ul>"),
    section("hidden", "<p hidden>x</p>"),
    section("picture", '<svg width="9" height="9"></svg>'),
    section("rule", "<hr>"),
    section("line", '<div style="border-top: 1px solid red"></div>'),
    section("band", '<div style="height: 8px; background: rgb(0, 0, 0)"></div>'),
    section("fade", '<div style="height: 8px; background: linear-gradient(red, blue)"></div>'),
    section("box", '<div style="height: 80px; padding: 8px; border: 1px solid transparent"></div>'),
    section("frame", '<div style="height: 80px; border: 1px solid red"></div>'),
    section("paper", '<div style="height: 80px; background: white"></div>'),
    section("flat", '<div style="width: 80px; background: red"></div>'),
  ].join("");
  const texts = {
    whole: { image: "1002 Bobr", link: "/search?limits=1003", answer: "1004 Odpověď" },
    half: { "rows.0.a": "1005", "rows.1.a": "1006", "goods.0": "1002 Bobr" },
    label: {},
    empty: {},
    hidden: {},
    picture: {},
    rule: {},
    line: {},
    band: {},
    fade: {},
    box: {},
    frame: {},
    paper: {},
    flat: {},
    gone: { heading: "1007 Ahoj" },
  };
  const buttons: Record<string, Record<string, string>> = {
    whole: { more: "1008 Koupit" },
    label: { more: "1009 Koupit" },
  };
  const components = [
    {
      token: "components",
      texts: Object.entries(texts).map(([component, t]) => ({
        component,
        texts: t,
        buttons: buttons[component] ?? {},
      })),
    },
  ];
  const file = path.join(await mkdtemp(path.join(tmpdir(), "measure-")), "components.json");
  await writeFile(file, JSON.stringify(components));
  const { log, report } = await measure(
    (req, res) => {
      seen.push(req.headers.cookie ?? "");
      res
        .writeHead(200, { "content-type": "text/html; charset=utf-8", "x-edge-subrequests": "1" })
        .end(html(req.headers.cookie?.includes("components") ? shown : "<p>Text</p>"));
    },
    [
      ...["--pages", "/", "--skip-lighthouse", "--no-fail"],
      ...["--cookie", "preview=live", "--components", file],
    ],
  );
  expect(
    report.results.map((r) => [r.path, r.kind, r.missingTexts]),
    log,
  ).toEqual([
    ["/", "home", []],
    [
      "/#components-1",
      "home",
      [
        "the component half does not show rows.a, goods",
        "the component label does not show more as a link",
        "the component empty does not show",
        "the component hidden does not show",
        "the component box does not show",
        "the component frame does not show",
        "the component paper does not show",
        "the component flat does not show",
        "the component gone does not show",
      ],
    ],
  ]);
  expect(new Set(seen.map((c) => c.split(";")[0]))).toEqual(
    new Set(["preview=live", "preview=components"]),
  );
});
