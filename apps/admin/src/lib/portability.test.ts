import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  fullMapping,
  guessMapping,
  headerRow,
  IMPORT_FIELDS,
  isWooCommerce,
  missingRequired,
  sampleCsv,
} from "./portability.ts";

describe("headerRow", () => {
  it("reads comma and semicolon headers with quotes and a BOM", () => {
    expect(headerRow("﻿Email,Name\r\na@x.cz,Anna")).toEqual(["Email", "Name"]);
    expect(headerRow('"E-mail";"Jméno; příjmení";Telefon\n1;2;3')).toEqual([
      "E-mail",
      "Jméno; příjmení",
      "Telefon",
    ]);
    expect(headerRow('a,"say ""hi""",c')).toEqual(["a", 'say "hi"', "c"]);
    expect(headerRow("sku\ttitle, long\tstock\n1\t2\t3")).toEqual(["sku", "title, long", "stock"]);
    expect(headerRow("")).toEqual([]);
  });
});

describe("isWooCommerce", () => {
  const fixture = (name: string) =>
    headerRow(
      readFileSync(
        new URL(`../../../../fixtures/woocommerce/${name}.csv`, import.meta.url),
        "utf8",
      ),
    );

  it("knows the export in English, Czech and Slovak, and no other product file", () => {
    for (const name of ["products", "header-cs", "header-sk"]) {
      expect(isWooCommerce(fixture(name)), name).toBe(true);
    }
    expect(isWooCommerce(["title", "sku", "price_cz"])).toBe(false);
    expect(isWooCommerce(["Handle", "Title", "Type", "Variant Price"])).toBe(false);
  });
});

describe("guessMapping", () => {
  it("maps same-named columns and reports missing required fields", () => {
    const m = guessMapping("orders", ["Order_Number", "EMAIL", "Total", "Poznámka"]);
    expect(m).toEqual({ order_number: "Order_Number", email: "EMAIL", total: "Total" });
    expect(missingRequired("orders", m)).toEqual(["placed_at", "currency"]);
    expect(missingRequired("subscribers", { email: "E-mail" })).toEqual([]);
    expect(missingRequired("subscribers", { email: "" })).toEqual(["email"]);
  });

  it("sends an explicit empty column for every unmapped field", () => {
    expect(fullMapping("subscribers", { email: "E-mail", locale: "" })).toEqual({
      email: "E-mail",
      locale: "",
      consent_at: "",
      consent_source: "",
      consent_ip: "",
      consent_text_version: "",
    });
  });
});

describe("sampleCsv", () => {
  it("has every field as a column that maps itself, and one filled-in row", () => {
    for (const kind of ["customers", "orders", "subscribers"] as const) {
      const csv = sampleCsv(kind);
      const headers = headerRow(csv);
      expect(headers).toEqual(IMPORT_FIELDS[kind].map((f) => f.name));
      expect(missingRequired(kind, guessMapping(kind, headers))).toEqual([]);
      const row = csv.trimEnd().split("\r\n")[1]?.split(",") ?? [];
      expect(row).toHaveLength(headers.length);
      expect(row.every(Boolean)).toBe(true);
    }
  });
});
