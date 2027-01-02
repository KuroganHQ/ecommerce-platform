import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { move as texts } from "../i18n/move/en.ts";
import {
  gain,
  type Move,
  NOTES,
  noteRows,
  type PartReport,
  PLATFORMS,
  resultOf,
  SHOPIFY_RIGHTS,
  shownMove,
  stepOf,
  written,
} from "./moving.ts";

const part = (more: Partial<PartReport>): PartReport => ({
  part: "products",
  total: null,
  read: 0,
  complete: true,
  error: null,
  created: 0,
  adopted: 0,
  known: 0,
  updated: 0,
  left_out: 0,
  active: 0,
  pictures: 0,
  examples: [],
  notes: [],
  sums: {},
  from: null,
  to: null,
  ...more,
});
const note = (code: string, count: number) => ({ code, count, examples: [] });
const move = (more: Partial<Move>): Move =>
  ({ status: "collecting", report: { parts: [] }, result: { parts: [] }, ...more }) as Move;

describe("the report", () => {
  it("has words for everything the server notes", () => {
    const root = join(import.meta.dirname, "../../../../crates/commerce/src/moving");
    const sources = readdirSync(root, { recursive: true, encoding: "utf8" })
      .filter((f) => f.endsWith(".rs"))
      .map((f) => readFileSync(join(root, f), "utf8").split("#[cfg(test)]")[0]);
    const written =
      /(?:\bnote|\bnotes|\bsaid|left_out|codes\.insert|Nobodys|push\()\(\s*"([a-z_]+)"/g;
    const codes = new Set(
      sources.flatMap((s) => [...(s ?? "").matchAll(written)].map((m) => m[1])),
    );
    const errors = Object.keys(texts.error);
    const unknown = [...codes].filter((c) => c && !(c in NOTES) && !errors.includes(c));
    expect(codes.size).toBeGreaterThan(40);
    expect(unknown.filter((c) => c !== "bad_cursor")).toEqual([]);
    expect(Object.keys(NOTES).filter((c) => !(c in texts.note))).toEqual([]);
  });

  it("sorts notes by what they ask of the merchant", () => {
    const parts = [
      part({ notes: [note("no_price", 2), note("sale_price", 9), note("from_the_future", 1)] }),
      part({ part: "orders", notes: [note("order_open", 5)] }),
    ];
    expect(noteRows(parts, "hand").map((n) => n.code)).toEqual(["order_open", "no_price"]);
    expect(noteRows(parts, "know").map((n) => n.count)).toEqual([9]);
    expect(noteRows(parts, "stays").map((n) => n.text)).toEqual(["move.note.other"]);
  });

  it("adds up what a part brings", () => {
    const { total, counts } = gain(part({ created: 3, known: 4, left_out: 2 }));
    expect(total).toBe(7);
    expect(counts.map((c) => c.key)).toEqual(["created", "known"]);
  });
});

describe("the result", () => {
  it("accounts for every record, also those the reader could not hand over", () => {
    const [p] = resultOf({
      report: {
        parts: [part({ read: 10, created: 9, left_out: 3, notes: [note("no_price", 1)] })],
      },
      result: {
        parts: [part({ read: 10, created: 8, left_out: 2, notes: [note("refused_here", 1)] })],
      },
    });
    expect([p?.created, p?.left_out]).toEqual([8, 4]);
    expect(p?.notes.map((n) => n.code)).toEqual(["no_price", "refused_here"]);
  });

  it("says what changed, not what was going to change", () => {
    const [p] = resultOf({
      report: { parts: [part({ notes: [note("price_changes", 9), note("stock_kept", 1)] })] },
      result: { parts: [part({ notes: [note("price_changes", 8), note("price_kept", 1)] })] },
    });
    expect(p?.notes.map((n) => [n.code, n.count])).toEqual([
      ["price_changes", 8],
      ["price_kept", 1],
    ]);
  });
});

describe("Shopify", () => {
  it("asks for the rights the reader uses", () => {
    const root = join(import.meta.dirname, "../../../../crates/commerce/src/moving/shopify");
    const source = readFileSync(join(root, "connection.rs"), "utf8");
    const scopes = /SCOPES: \[&str; \d+\] = \[([^\]]+)\]/.exec(source)?.[1] ?? "";
    expect([...SHOPIFY_RIGHTS]).toEqual([...scopes.matchAll(/"(\w+)"/g)].map((m) => m[1]));
  });
});

describe("the page", () => {
  it("opens on the open move, else on the last finished one", () => {
    const [done, open, old] = [
      move({ id: "a", status: "done" }),
      move({ id: "b", status: "failed" }),
      move({ id: "c", status: "cancelled" }),
    ];
    expect(shownMove([done, open])?.id).toBe("b");
    expect(shownMove([old, done])?.id).toBe("a");
    expect(shownMove([old])).toBeUndefined();
  });

  it("knows its step", () => {
    expect(stepOf(undefined)).toBe(1);
    expect(stepOf(move({ status: "ready" }))).toBe(3);
    expect(stepOf(move({ status: "ready" }), true)).toBe(2);
    expect(stepOf(move({ status: "failed", failed_step: "reading" }))).toBe(2);
    expect(stepOf(move({ status: "failed", failed_step: "writing" }))).toBe(4);
  });

  it("counts records, not parts", () => {
    const m = move({
      report: { parts: [part({ read: 10 }), part({ part: "orders", read: 30 })] },
      result: { parts: [part({ read: 10 }), part({ part: "orders", read: 5 })] },
    });
    expect(written(m)).toEqual({ done: 15, total: 40 });
  });

  it("offers a file for every platform, the products first", () => {
    for (const p of PLATFORMS) {
      if (p.ways.includes("files")) expect(p.files[0]?.first).toBe(true);
      for (const f of p.files) expect(f.steps.length).toBeGreaterThan(1);
    }
  });
});
