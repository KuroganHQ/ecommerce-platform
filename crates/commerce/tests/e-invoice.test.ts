import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { beforeAll, expect, test } from "vitest";

const RULES = [
  {
    url: "https://raw.githubusercontent.com/ConnectingEurope/eInvoicing-EN16931/validation-1.3.16/ubl/xslt/EN16931-UBL-validation.xslt",
    sha256: "39f9d282867f1a49e7708d9e29a53da89643e1ee56f10cec1ebcf1277595fcbd",
  },
  {
    url: "https://raw.githubusercontent.com/phax/phive-rules/phive-rules-parent-pom-5.1.4/phive-rules-peppol/src/main/resources/external/schematron/openpeppol/2026.5/xslt/PEPPOL-EN16931-UBL.xslt",
    sha256: "8c318aad5a3fc1fc69897422e1d2f631d8894069be5ac20e3475c7e6a2b62aeb",
  },
];

const golden = join(import.meta.dirname, "golden");
const cache = join(import.meta.dirname, "../../../node_modules/.cache/e-invoice-rules");
const xslt3 = createRequire(import.meta.url).resolve("xslt3/xslt3.js");
const run = (...args: string[]) =>
  execFileSync(process.execPath, [xslt3, ...args], { encoding: "utf8" });

async function compiled({ url, sha256 }: (typeof RULES)[number]) {
  const xslt = join(cache, `${sha256}.xslt`);
  if (!existsSync(xslt)) {
    const res = await fetch(url);
    if (!res.ok) throw new Error(`${url}: ${res.status}`);
    writeFileSync(xslt, Buffer.from(await res.arrayBuffer()));
  }
  expect(createHash("sha256").update(readFileSync(xslt)).digest("hex"), url).toBe(sha256);
  const sef = join(mkdtempSync(join(tmpdir(), "e-invoice-")), "rules.sef.json");
  run(`-xsl:${xslt}`, `-export:${sef}`, "-nogo");
  return sef;
}

let rules: string[];
beforeAll(async () => {
  mkdirSync(cache, { recursive: true });
  rules = await Promise.all(RULES.map(compiled));
}, 120_000);

function brokenRuleIds(file: string) {
  return rules.flatMap((sef) => {
    const report = run(`-xsl:${sef}`, `-s:${file}`);
    expect(report).toContain("svrl:fired-rule");
    return [...report.matchAll(/<svrl:failed-assert[^>]*?\bid="([^"]+)"/g)].map((m) => m[1]);
  });
}

const files = readdirSync(golden).filter((f) => f.startsWith("e-invoice-"));

test("there are files to check", () => expect(files.length).toBeGreaterThan(0));

test.each(files)("%s passes the official rules", { timeout: 30_000 }, (file) => {
  expect(brokenRuleIds(join(golden, file))).toEqual([]);
});

test("both rule sets refuse a wrong file", { timeout: 30_000 }, () => {
  const file = join(mkdtempSync(join(tmpdir(), "e-invoice-")), "wrong.xml");
  const xml = readFileSync(join(golden, "e-invoice-cod.xml"), "utf8")
    .replace(/(?<=<cbc:PayableAmount[^>]*>)[^<]+/, "1.23")
    .replace(/<cac:OrderReference>.*?<\/cac:OrderReference>/s, "");
  writeFileSync(file, xml);
  expect(brokenRuleIds(file)).toEqual(expect.arrayContaining(["BR-CO-16", "PEPPOL-EN16931-R003"]));
});
