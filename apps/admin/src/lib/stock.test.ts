import { describe, expect, it } from "vitest";
import { stockChange, usualReason } from "./stock.ts";

describe("stockChange", () => {
  it("a plain number is the counted stock", () => {
    expect(stockChange(" 35 ", 25)).toEqual({ body: { on_hand: 35 }, after: 35 });
    expect(stockChange("0", 25)).toEqual({ body: { on_hand: 0 }, after: 0 });
  });

  it("a signed number is added or taken away, also from a stock below zero", () => {
    expect(stockChange("+10", 25)).toEqual({ body: { delta: 10 }, after: 35 });
    expect(stockChange("-3", 25)).toEqual({ body: { delta: -3 }, after: 22 });
    expect(stockChange("−3", 25)).toEqual({ body: { delta: -3 }, after: 22 });
    expect(stockChange("+3", -5)).toEqual({ body: { delta: 3 }, after: -2 });
    expect(stockChange("-2", 1)).toEqual({ body: { delta: -2 }, after: -1 });
  });

  it("is undefined for what is not a whole number", () => {
    for (const text of ["", "+", "ten", "1.5", "1e3", "99999999999999999999"])
      expect(stockChange(text, 5), text).toBeUndefined();
  });
});

describe("usualReason", () => {
  it("follows what was typed", () => {
    expect(usualReason("35")).toBe("count");
    expect(usualReason("+5")).toBe("delivery");
    expect(usualReason("-5")).toBe("loss");
    expect(usualReason("−5")).toBe("loss");
    expect(usualReason("")).toBe("count");
  });
});
