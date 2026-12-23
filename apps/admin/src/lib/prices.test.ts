import { describe, expect, it } from "vitest";
import {
  priceChanges,
  priceKey,
  type StoredPrice,
  type TypedPrices,
  typedFields,
} from "./prices.ts";

const lists = ["czk", "eur"];
const variants = ["s", "m"];
const stored = (prices: Record<string, StoredPrice>) => (list: string, variant: string) =>
  prices[priceKey(list, variant)];
const work = (typed: TypedPrices, prices: Record<string, StoredPrice> = {}) =>
  priceChanges(typed, lists, variants, stored(prices));

describe("priceChanges", () => {
  it("sends what was typed, by list, beside what is stored", () => {
    const typed = {
      "czk/s": { price: "510" },
      "czk/m": { compareAt: "700" },
      "eur/s": { price: "20,50" },
    };
    const prices = {
      "czk/s": { amount_minor: 49_900, compare_at_minor: 60_000 },
      "czk/m": { amount_minor: 54_990 },
    };
    expect(work(typed, prices)).toEqual({
      changes: [
        {
          list: "czk",
          items: [
            { variant_id: "s", amount_minor: 51_000, compare_at_minor: 60_000 },
            { variant_id: "m", amount_minor: 54_990, compare_at_minor: 70_000 },
          ],
        },
        { list: "eur", items: [{ variant_id: "s", amount_minor: 2_050, compare_at_minor: null }] },
      ],
      problems: [],
    });
  });

  it("an equal amount is not a change", () => {
    const typed = { "czk/s": { price: "510" }, "czk/m": { compareAt: "" } };
    const prices = { "czk/s": { amount_minor: 51_000 }, "czk/m": { amount_minor: 100 } };
    expect(work(typed, prices)).toEqual({ changes: [], problems: [] });
    expect(work({ "czk/s": { price: "" } })).toEqual({ changes: [], problems: [] });
  });

  it("leaves out variants and lists that are gone", () => {
    expect(work({ "czk/xl": { price: "5" }, "pln/s": { price: "5" } })).toEqual({
      changes: [],
      problems: [],
    });
  });

  it("names the fields that cannot be saved, and still gives the others", () => {
    const prices = { "czk/s": { amount_minor: 50_000 } };
    expect(
      work({ "eur/m": { price: "abc" }, "czk/s": { compareAt: "x" } }, prices).problems[0],
    ).toEqual({ list: "czk", variant: "s", field: "compareAt", code: "invalid_price" });
    const both = work({ "czk/s": { price: "x" }, "eur/m": { price: "9" } }, prices);
    expect(both.problems).toHaveLength(1);
    expect(both.changes.map((c) => c.list)).toEqual(["eur"]);
    expect(work({ "czk/s": { price: " " } }, prices).problems[0]).toEqual({
      list: "czk",
      variant: "s",
      field: "price",
      code: "price_cleared",
    });
    expect(work({ "eur/m": { compareAt: "9" } }).problems[0]).toEqual({
      list: "eur",
      variant: "m",
      field: "price",
      code: "invalid_price",
    });
  });

  it("sends a compare-at price below the price: whether it is allowed is the server's answer", () => {
    const typed = { "czk/s": { compareAt: "500" } };
    const prices = { "czk/s": { amount_minor: 50_000 } };
    expect(work(typed, prices)).toEqual({
      changes: [
        {
          list: "czk",
          items: [{ variant_id: "s", amount_minor: 50_000, compare_at_minor: 50_000 }],
        },
      ],
      problems: [],
    });
  });
});

describe("typedFields", () => {
  const now = { amount_minor: 60_000, compare_at_minor: 90_000 };

  it("names a good price beside a half-typed compare-at price", () => {
    expect(typedFields({ price: "777", compareAt: "12x" }, now)).toEqual([
      ["price", "777"],
      ["compareAt", "12x"],
    ]);
    expect(typedFields({ price: "9,-" }, undefined)).toEqual([["price", "9,-"]]);
  });

  it("names an amount that was cleared", () => {
    expect(typedFields({ compareAt: " " }, now)).toEqual([["compareAt", ""]]);
    expect(typedFields({ price: "" }, now)).toEqual([["price", ""]]);
  });

  it("leaves out what is the same as the stored amount", () => {
    expect(typedFields({ price: "600", compareAt: "900,00" }, now)).toEqual([]);
    expect(typedFields({ price: "", compareAt: "" }, undefined)).toEqual([]);
    expect(typedFields(undefined, now)).toEqual([]);
  });
});
