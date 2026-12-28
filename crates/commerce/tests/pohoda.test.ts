import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { beforeAll, expect, test } from "vitest";
import { memoryPages, validateXML, type XMLFileInfo } from "xmllint-wasm";

const golden = join(import.meta.dirname, "golden");
const cache = join(import.meta.dirname, "../../../node_modules/.cache/pohoda-schemas");
const files = readdirSync(golden).filter((f) => f.startsWith("pohoda-"));
const editionOf = (file: string) => (file.startsWith("pohoda-sk") ? "sk" : "cz");

async function schema(edition: string, name: string) {
  const path = join(cache, edition, name);
  if (!existsSync(path)) {
    const url = `https://www.stormware.${edition}/xml/schema/version_2/${name}`;
    const res = await fetch(url);
    if (!res.ok) throw new Error(`${url}: ${res.status}`);
    writeFileSync(path, Buffer.from(await res.arrayBuffer()));
  }
  const text = new TextDecoder("windows-1250").decode(readFileSync(path));
  return text.replace(/encoding="windows-1250"/i, 'encoding="UTF-8"');
}

/** The schema of a POHODA file and everything it imports. */
async function schemas(edition: string) {
  mkdirSync(join(cache, edition), { recursive: true });
  const found = new Map<string, string>();
  let wanted = ["data.xsd"];
  while (wanted.length) {
    const texts = await Promise.all(wanted.map((name) => schema(edition, name)));
    for (const [i, name] of wanted.entries()) found.set(name, texts[i] ?? "");
    const imported = texts.flatMap((text) =>
      [...text.matchAll(/schemaLocation="([^"]+)"/g)].map((m) => m[1] ?? ""),
    );
    wanted = [...new Set(imported)].filter((name) => !found.has(name));
  }
  return [...found].map(([fileName, contents]) => ({ fileName, contents }));
}

const known: Record<string, XMLFileInfo[]> = {};
beforeAll(async () => {
  for (const edition of ["cz", "sk"]) known[edition] = await schemas(edition);
}, 120_000);

async function problems(edition: string, contents: string) {
  const [data, ...imported] = known[edition] ?? [];
  if (!data) throw new Error(`no schemas for ${edition}`);
  const { errors } = await validateXML({
    xml: { fileName: "export.xml", contents },
    schema: data,
    preload: imported,
    maxMemoryPages: memoryPages.GiB,
  });
  return errors.map((e) => e.message);
}

test("there are files of both editions", () =>
  expect([...new Set(files.map(editionOf))].sort()).toEqual(["cz", "sk"]));

test.each(files)("%s is valid by the POHODA schemas", { timeout: 60_000 }, async (file) => {
  const xml = readFileSync(join(golden, file), "utf8");
  expect(await problems(editionOf(file), xml)).toEqual([]);
});

test("the schemas refuse a wrong file", { timeout: 60_000 }, async () => {
  const xml = readFileSync(join(golden, "pohoda-cz.xml"), "utf8");
  const wrong = xml.replace(">issuedInvoice<", ">invoice<");
  expect((await problems("cz", wrong)).join()).toContain("invoiceType");
});
