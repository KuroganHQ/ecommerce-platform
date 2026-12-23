import { describe, expect, it } from "vitest";
import {
  priceChanges,
  sharedText,
  type TypedAmounts,
  typeAmount,
  withoutUnchanged,
} from "./price-list.ts";

const known = {
  mug: { amount_minor: 24_900, compare_at_minor: 29_900 },
  bag: { amount_minor: 49_900 },
};

const typing = (texts: Record<string, string>): TypedAmounts =>
  Object.entries(texts).reduce<TypedAmounts>(
    (typed, [id, text]) => typeAmount(typed, [id], text, known),
    {},
  );

describe("typed prices", () => {
  it("sends only the amount, never the price before the discount it has seen", () => {
    expect(priceChanges(typing({ mug: "259", bag: "499,90", tee: "10" }), known)).toEqual({
      items: [
        { variant_id: "mug", amount_minor: 25_900 },
        { variant_id: "bag", amount_minor: 49_990 },
        { variant_id: "tee", amount_minor: 1_000 },
      ],
      problems: {},
    });
  });
  it("an equal amount and an emptied field are not a change", () => {
    expect(priceChanges(typing({ mug: "249,00", bag: " " }), known)).toEqual({
      items: [],
      problems: {},
    });
  });
  it("names the fields that cannot be saved, and why", () => {
    expect(priceChanges(typing({ mug: "299", bag: "abc", tee: "5" }), known)).toEqual({
      items: [{ variant_id: "tee", amount_minor: 500 }],
      problems: { mug: "not_below_before", bag: "unreadable" },
    });
  });
});

describe("leaving a field", () => {
  it("forgets a draft that says what is stored, so a later change by somebody else stays", () => {
    const left = withoutUnchanged(typing({ mug: "249", bag: "" }), ["mug", "bag"], known);
    expect(left).toEqual({});
    const changedMeanwhile = { ...known, mug: { amount_minor: 19_900 } };
    expect(priceChanges(left, changedMeanwhile).items).toEqual([]);
  });
  it("forgets it too when the list refreshed while the field was still open", () => {
    const refreshed = { ...known, mug: { amount_minor: 19_900 } };
    const typed = typeAmount(typing({ mug: "24" }), ["mug"], "249", refreshed);
    expect(priceChanges(typed, refreshed)).toEqual({ items: [], problems: {} });
    expect(withoutUnchanged(typed, ["mug"], refreshed)).toEqual({});
  });
  it("keeps what differs, what cannot be read and what other fields hold", () => {
    const typed = typing({ mug: "250", bag: "abc", tee: "" });
    expect(withoutUnchanged(typed, ["mug", "bag"], known)).toEqual(typed);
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
