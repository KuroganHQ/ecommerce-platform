import { describe, expect, it } from "vitest";
import { priceChanges, sharedText } from "./price-list.ts";

const known = {
  mug: { amount_minor: 24_900, compare_at_minor: 29_900 },
  bag: { amount_minor: 49_900 },
};

describe("typed prices", () => {
  it("sends what differs and keeps the price before discount", () => {
    expect(priceChanges({ mug: "259", bag: "499,90", tee: "10" }, known)).toEqual({
      items: [
        { variant_id: "mug", amount_minor: 25_900, compare_at_minor: 29_900 },
        { variant_id: "bag", amount_minor: 49_990, compare_at_minor: null },
        { variant_id: "tee", amount_minor: 1_000, compare_at_minor: null },
      ],
      invalid: [],
    });
  });
  it("an equal amount and an emptied field are not a change", () => {
    expect(priceChanges({ mug: "249,00", bag: " " }, known)).toEqual({ items: [], invalid: [] });
  });
  it("names the fields it cannot read", () => {
    expect(priceChanges({ mug: "abc", bag: "500" }, known)).toEqual({
      items: [{ variant_id: "bag", amount_minor: 50_000, compare_at_minor: null }],
      invalid: ["mug"],
    });
  });
});

describe("one field for all variants of a product", () => {
  it("shows their price only when it is the same", () => {
    expect(sharedText(["249.00", "249"])).toBe("249.00");
    expect(sharedText(["", ""])).toBe("");
    expect(sharedText(["249.00", "259.00"])).toBeUndefined();
    expect(sharedText(["249.00", ""])).toBeUndefined();
    expect(sharedText(["abc", "abc"])).toBe("abc");
  });
});
