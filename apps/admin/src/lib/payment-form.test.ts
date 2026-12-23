import { describe, expect, it } from "vitest";
import { fromMinutes, spacedIban, toMinutes } from "./payment-form.ts";

describe("time a customer has to pay", () => {
  it("is shown in the largest whole unit", () => {
    expect(fromMinutes(null)).toEqual({ count: "", unit: "hours" });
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

it("an IBAN is read in groups of four", () => {
  expect(spacedIban("CZ6508000000192000145399")).toBe("CZ65 0800 0000 1920 0014 5399");
});
