import { describe, expect, it } from "vitest";
import cases from "../../../../crates/commerce/src/themes/contrast-cases.json" with {
  type: "json",
};
import {
  after,
  changedKeys,
  contrast,
  hardToRead,
  inScreenColours,
  realChanges,
  refusedPairs,
  withChanges,
} from "./look.ts";
import type { TokenGroups } from "./themes.ts";

const live: TokenGroups = {
  colors: { background: "#ffffff", foreground: "#111317", buy: "#2448c9", "buy-hover": "#1c3aa8" },
  fonts: { sans: "Arial, Helvetica, sans-serif" },
  radius: { md: "12px" },
};
const pairs = [
  { text: "foreground", on: "background", min: 4.5 },
  { text: "buy-label", on: "buy", min: 4.5 },
  { text: "buy-label", on: "buy-hover", min: 4.5 },
  { text: "sale", on: "background", min: 4.5 },
];
const problems = (changes: Record<string, string>, from = live) =>
  hardToRead(withChanges(from, changes), from, pairs);

describe("a pair of colours that is hard to read", () => {
  it.each(cases)("%s on %s has the ratio the server calculates", (text, on, ratio, screen) => {
    const key = text === "buy-label" ? text : "text";
    expect(
      contrast({ text: text ?? "", buy: on ?? "" }, { text: key, on: "buy" })?.toFixed(2),
    ).toBe(ratio);
    expect(inScreenColours(on ?? "")).toBe(screen === "screen");
  });

  it("is named with its changed colours", () => {
    const named = (changes: Record<string, string>) =>
      problems(changes).map((p) => [p.text, p.on, p.marked]);
    expect(named({ "colors.buy": "#309900" })).toEqual([["buy-label", "buy", ["colors.buy"]]]);
    expect(named({ "colors.foreground": "#767676" })).toEqual([]);
    expect(named({ "colors.foreground": "#777777" })).toEqual([
      ["foreground", "background", ["colors.foreground"]],
    ]);
  });

  it("is taken from the server's answer when the server refuses more", () => {
    const detail =
      "buy-label on buy is 3.70:1, below 4.5:1; panel-foreground on panel-raised is 6.10:1, below 7.5:1";
    expect(refusedPairs(detail)).toEqual([
      { text: "buy-label", on: "buy", min: 4.5, ratio: 3.7, marked: ["colors.buy"] },
      {
        text: "panel-foreground",
        on: "panel-raised",
        min: 7.5,
        ratio: 6.1,
        marked: ["colors.panel-foreground", "colors.panel-raised"],
      },
    ]);
    expect(refusedPairs("something else")).toEqual([]);
  });

  it("counts only when one of its two colours changed", () => {
    const bad = withChanges(live, { "colors.foreground": "#cccccc" });
    expect(problems({ "colors.buy": "#1c3aa8" }, bad)).toEqual([]);
    expect(problems({ "colors.background": "#fefefe" }, bad)).toHaveLength(1);
  });

  it("is not guessed while a colour is half typed", () => {
    expect(problems({ "colors.buy": "#30" })).toEqual([]);
  });
});

describe("what the merchant typed", () => {
  it("is laid over the live values the theme has", () => {
    const shown = withChanges(live, { "colors.buy": "#aa0000", "colors.gone": "#000000" });
    expect(shown).toEqual({ ...live, colors: { ...live.colors, buy: "#aa0000" } });
    expect(changedKeys(live, shown)).toEqual(["colors.buy"]);
    expect(changedKeys(live, structuredClone(live))).toEqual([]);
  });

  it("and put back to its start is no change", () => {
    const typed = { "colors.buy": " #2448c9", "radius.md": "8px" };
    expect(realChanges(typed, live)).toEqual({ "radius.md": "8px" });
  });

  it("during a save stays, also when it is the value from before the save", () => {
    const sent = { "colors.buy": "#aa0000", "radius.md": "8px" };
    const now = { "colors.buy": "#2448c9", "radius.md": "8px", "fonts.sans": "x" };
    expect(after(now, sent)).toEqual({ "colors.buy": "#2448c9", "fonts.sans": "x" });
  });
});
