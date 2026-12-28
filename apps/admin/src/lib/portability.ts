/**
 * CSV import helpers (WP13b): the fields each import kind understands (mirrors
 * `commerce::portability::import_*::FIELDS`), reading a file's header row in the browser for
 * the column mapping, and the default mapping (same name, case-insensitive).
 */
import type { Schemas } from "./api.ts";

export type ImportKind = Schemas["DataImportKind"];

export interface ImportField {
  name: string;
  required: boolean;
}

const f = (name: string, required = false): ImportField => ({ name, required });

export const IMPORT_FIELDS: Record<ImportKind, ImportField[]> = {
  customers: [
    f("email", true),
    f("name"),
    f("phone"),
    f("locale"),
    f("company"),
    f("street"),
    f("city"),
    f("postal_code"),
    f("country"),
  ],
  orders: [
    f("order_number", true),
    f("placed_at", true),
    f("email", true),
    f("currency", true),
    f("total", true),
    f("status"),
    f("name"),
    f("phone"),
    f("company"),
    f("street"),
    f("city"),
    f("postal_code"),
    f("country"),
    f("sku"),
    f("item_name"),
    f("quantity"),
    f("unit_price"),
  ],
  subscribers: [
    f("email", true),
    f("locale"),
    f("consent_at"),
    f("consent_source"),
    f("consent_ip"),
    f("consent_text_version"),
  ],
  products: [],
};

export const MAX_IMPORT_BYTES = 20 * 1024 * 1024;

/**
 * The header row of a CSV text: separated by what the first line has most of, `,`, `;` or a tab
 * (the server sniffs the same way), quotes honoured, BOM and whitespace stripped.
 */
export function headerRow(text: string): string[] {
  const body = text.startsWith("﻿") ? text.slice(1) : text;
  const firstLine = body.split(/\r?\n/, 1)[0] ?? "";
  const count = (c: string) => firstLine.split(c).length - 1;
  const sep = [";", "\t"].reduce((best, c) => (count(c) > count(best) ? c : best), ",");
  const cells: string[] = [];
  let cell = "";
  let quoted = false;
  for (let i = 0; i < body.length; i++) {
    const ch = body[i];
    if (quoted) {
      if (ch === '"' && body[i + 1] === '"') {
        cell += '"';
        i++;
      } else if (ch === '"') quoted = false;
      else cell += ch;
    } else if (ch === '"') quoted = true;
    else if (ch === sep) {
      cells.push(cell.trim());
      cell = "";
    } else if (ch === "\n" || ch === "\r") break;
    else cell += ch;
  }
  cells.push(cell.trim());
  return cells.filter((c) => c !== "");
}

/** WooCommerce's product export, whose header is in the language of its admin. */
export function isWooCommerce(headers: string[]): boolean {
  const has = (...names: string[]) => headers.some((h) => names.includes(h.toLowerCase()));
  return has("type", "typ") && has("regular price", "běžná cena", "normálna cena");
}

/** Field → header for every field whose name matches a header (case-insensitive). */
export function guessMapping(kind: ImportKind, headers: string[]): Record<string, string> {
  const out: Record<string, string> = {};
  for (const field of IMPORT_FIELDS[kind]) {
    const match = headers.find((h) => h.toLowerCase() === field.name);
    if (match) out[field.name] = match;
  }
  return out;
}

/**
 * The mapping sent to the API: every field of the kind, `""` for "not in the file" (the
 * server would otherwise fall back to a same-named column).
 */
export function fullMapping(
  kind: ImportKind,
  mapping: Record<string, string>,
): Record<string, string> {
  return Object.fromEntries(IMPORT_FIELDS[kind].map((x) => [x.name, mapping[x.name] ?? ""]));
}

/** Required fields without a column. */
export function missingRequired(kind: ImportKind, mapping: Record<string, string>): string[] {
  return IMPORT_FIELDS[kind].filter((x) => x.required && !mapping[x.name]).map((x) => x.name);
}

const SAMPLE: Record<string, string> = {
  email: "jana.novakova@example.com",
  name: "Jana Nováková",
  phone: "+420777123456",
  locale: "cs",
  company: "Novákovi s.r.o.",
  street: "Dlouhá 12",
  city: "Praha",
  postal_code: "11000",
  country: "CZ",
  order_number: "2025001",
  placed_at: "2025-03-14 10:30",
  currency: "CZK",
  total: "590.00",
  status: "delivered",
  sku: "TASKA-01",
  item_name: "Plátěná taška",
  quantity: "1",
  unit_price: "590.00",
  consent_at: "2025-03-14 10:30",
  consent_source: "newsletter form",
  consent_ip: "192.0.2.1",
  consent_text_version: "1",
};

/** A file the importer accepts as it is: every column of the kind and one example row. */
export function sampleCsv(kind: ImportKind): string {
  const names = IMPORT_FIELDS[kind].map((x) => x.name);
  return `${names.join(",")}\r\n${names.map((name) => SAMPLE[name]).join(",")}\r\n`;
}

/** Triggers a browser download of `data` as a pretty-printed JSON file. */
export function downloadJson(data: unknown, filename: string): void {
  download(JSON.stringify(data, null, 2), "application/json", filename);
}

export function download(content: BlobPart, type: string, filename: string): void {
  const blob = new Blob([content], { type });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
