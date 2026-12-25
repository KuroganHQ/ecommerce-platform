import { describe, expect, it } from "vitest";
import { type HomeContent, homeDifferences } from "./home-diff.ts";

const blog = (id: string, more: object = {}) => ({ id, type: "blog" as const, ...more });
const page = (...sections: HomeContent["sections"]): HomeContent => ({ hero: {}, sections });
const found = (tested: HomeContent, live: HomeContent) =>
  homeDifferences(tested, live).sections.map(({ section, how }) => [section.id, ...how]);
const [a, b, c, d] = [blog("a"), blog("b"), blog("c"), blog("d")];

describe("what a tested home page changes", () => {
  it("names one section when one section moved, whichever way it went", () => {
    expect(found(page(d, a, b, c), page(a, b, c, d))).toEqual([["d", "moved"]]);
    expect(found(page(b, c, d, a), page(a, b, c, d))).toEqual([["a", "moved"]]);
    expect(found(page(b, a), page(a, b)), "of two, the one that went up").toEqual([["b", "moved"]]);
  });

  it("does not call sections moved that only made room for another", () => {
    expect(found(page(a, d, b, c), page(a, b, c))).toEqual([["d", "added"]]);
    expect(found(page(a, c), page(a, b, c))).toEqual([["b", "removed"]]);
  });

  it("names a section that moved and changed once, with both", () => {
    const text = blog("c", { heading: { cs: "Čtení", sk: "Čítanie" } });
    expect(found(page(text, a, b), page(a, b, c))).toEqual([["c", "moved", "changed"]]);
  });

  it("counts a section that is hidden as one that is not there", () => {
    const hidden = blog("b", { hidden: true });
    expect(found(page(a, hidden), page(a, b))).toEqual([["b", "removed"]]);
    expect(found(page(a, b), page(a, hidden))).toEqual([["b", "added"]]);
    expect(found(page(a, hidden), page(a))).toEqual([]);
  });

  it("says where a section stands, a removed one on the live page, the banner being the first", () => {
    const at = (tested: HomeContent, live: HomeContent) =>
      homeDifferences(tested, live).sections.map(({ section, at }) => [section.id, at]);
    const hidden = blog("x", { hidden: true });
    expect(at(page(a, hidden, d, c), page(a, b, c))).toEqual([
      ["d", 3],
      ["b", 3],
    ]);
  });

  it("sees no difference in the order of languages", () => {
    const live = { hero: { title: { cs: "Jaro", sk: "Jar" } }, sections: [a] };
    const same = { hero: { title: { sk: "Jar", cs: "Jaro" } }, sections: [a] };
    expect(homeDifferences(same, live)).toEqual({ hero: false, sections: [] });
    expect(homeDifferences(page(a), live).hero).toBe(true);
  });
});
