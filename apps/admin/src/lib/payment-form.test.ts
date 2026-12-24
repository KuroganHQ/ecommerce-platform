import { describe, expect, it } from "vitest";
import { fromMinutes, leftWithout, spacedIban, toMinutes, toPosition } from "./payment-form.ts";

describe("time a customer has to pay", () => {
  it("is shown in the largest whole unit", () => {
    expect(fromMinutes(30)).toEqual({ count: "30", unit: "minutes" });
    expect(fromMinutes(90)).toEqual({ count: "90", unit: "minutes" });
    expect(fromMinutes(120)).toEqual({ count: "2", unit: "hours" });
    expect(fromMinutes(10080)).toEqual({ count: "7", unit: "days" });
  });

  it("goes back to minutes; empty means the usual time", () => {
    expect(toMinutes({ count: " ", unit: "days" })).toBeNull();
    expect(toMinutes({ count: " 7 ", unit: "days" })).toBe(10080);
    expect(toMinutes({ count: "2", unit: "hours" })).toBe(120);
  });

  it("refuses what the API refuses: under 5 minutes, over 30 days, not a whole number", () => {
    expect(toMinutes({ count: "4", unit: "minutes" })).toBeUndefined();
    expect(toMinutes({ count: "5", unit: "minutes" })).toBe(5);
    expect(toMinutes({ count: "30", unit: "days" })).toBe(43200);
    expect(toMinutes({ count: "31", unit: "days" })).toBeUndefined();
    expect(toMinutes({ count: "1.5", unit: "days" })).toBeUndefined();
    expect(toMinutes({ count: "x", unit: "days" })).toBeUndefined();
  });
});

it("a place in the list is a whole number from 0 to 10000, as in the API", () => {
  expect(toPosition(" 0 ")).toBe(0);
  expect(toPosition("10000")).toBe(10000);
  for (const bad of ["10001", "-1", "1.5", "", "x"]) expect(toPosition(bad)).toBeUndefined();
});

it("an IBAN is read in groups of four", () => {
  expect(spacedIban("CZ6508000000192000145399")).toBe("CZ65 0800 0000 1920 0014 5399");
});

describe("what customers can still pay with once a method is off", () => {
  const card = { kind: "stripe", offered: true, test: false, checked: true };
  const cash = { kind: "cod", offered: true, test: false, checked: true };
  const trial = { kind: "fake", offered: true, test: true, checked: true };

  it("is nothing when the last offered method goes", () => {
    expect(leftWithout("stripe", [card])).toBe("nothing");
    expect(leftWithout("stripe", [card, { ...cash, offered: false }])).toBe("nothing");
    expect(leftWithout("fake", [trial])).toBe("nothing");
  });

  it("is only a test when no method that brings money stays", () => {
    expect(leftWithout("stripe", [card, trial])).toBe("test");
    expect(leftWithout("cod", [cash, { ...card, test: true }])).toBe("test");
  });

  it("needs no question when a real method stays or nothing real goes", () => {
    expect(leftWithout("stripe", [card, cash, trial])).toBeUndefined();
    expect(leftWithout("fake", [trial, { ...card, test: true }])).toBeUndefined();
    expect(leftWithout("stripe", [{ ...card, offered: false }])).toBeUndefined();
  });

  it("is unknown when the only other method could not be checked", () => {
    const unchecked = { ...cash, checked: false };
    expect(leftWithout("stripe", [card, unchecked])).toBe("unknown");
    expect(leftWithout("stripe", [card, unchecked, { ...trial }])).toBe("unknown");
    expect(leftWithout("fake", [trial, unchecked])).toBe("unknown");
    expect(
      leftWithout("fake", [trial, unchecked, { ...card, kind: "bank_transfer" }]),
    ).toBeUndefined();
  });
});
