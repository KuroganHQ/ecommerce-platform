import { describe, expect, it } from "vitest";
import { priceChanges, sharedText, withoutUnchanged } from "./price-list.ts";

const known = {
  mug: { amount_minor: 24_900, compare_at_minor: 29_900 },
  bag: { amount_minor: 49_900 },
};

describe("typed prices", () => {
  it("sends only the amount, never the price before the discount it has seen", () => {
    expect(priceChanges({ mug: "259", bag: "499,90", tee: "10" }, known)).toEqual({
      items: [
        { variant_id: "mug", amount_minor: 25_900 },
        { variant_id: "bag", amount_minor: 49_990 },
        { variant_id: "tee", amount_minor: 1_000 },
      ],
      problems: {},
    });
  });
  it("an equal amount and an emptied field are not a change", () => {
    expect(priceChanges({ mug: "249,00", bag: " " }, known)).toEqual({
      items: [],
      problems: {},
    });
  });
  it("names the fields that cannot be saved, and why", () => {
    expect(priceChanges({ mug: "299", bag: "abc", tee: "5" }, known)).toEqual({
      items: [{ variant_id: "tee", amount_minor: 500 }],
      problems: { mug: "not_below_before", bag: "unreadable" },
    });
  });
});

describe("what is typed and what is stored", () => {
  it("forgets a draft that says what is stored, so a later change by somebody else stays", () => {
    const left = withoutUnchanged({ mug: "249", bag: "" }, ["mug", "bag"], known);
    expect(left).toEqual({});
    const changedMeanwhile = { ...known, mug: { amount_minor: 19_900 } };
    expect(priceChanges(left, changedMeanwhile).items).toEqual([]);
  });
  it("the first price is a change again once somebody stored the typed one", () => {
    const stored = { ...known, bag: { amount_minor: 52_000 } };
    expect(withoutUnchanged({ bag: "520" }, ["bag"], stored)).toEqual({});
    expect(priceChanges({ bag: "499" }, stored).items).toEqual([
      { variant_id: "bag", amount_minor: 49_900 },
    ]);
  });
  it("keeps what differs, what cannot be read and the other fields", () => {
    const typed = { mug: "250", bag: "abc" };
    expect(withoutUnchanged(typed, ["mug", "bag"], known)).toEqual(typed);
    expect(withoutUnchanged({ mug: "249", bag: "499" }, ["bag"], known)).toEqual({ mug: "249" });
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
