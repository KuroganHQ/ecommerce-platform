import { describe, expect, it } from "vitest";
import { altField, displayValue, isHtml, minorToMajor, requestsLeft } from "./ai.ts";

describe("AI preview helpers", () => {
  it("renders text, block lists and menu labels", () => {
    expect(displayValue("name", "Tričko")).toBe("Tričko");
    expect(displayValue("seo_title", null)).toBe("");
    expect(
      displayValue("blocks", [
        { type: "heading", text: "A <b>", level: 2 },
        { type: "rich_text", html: "<p>B</p>" },
        { type: "faq", items: [{ question: "Q?", answer_html: "<p>A.</p>" }] },
        {
          type: "table",
          caption: "T",
          columns: ["", "Pas"],
          rows: [
            ["S", "70"],
            ["<M", "> 70"],
          ],
        },
      ]),
    ).toBe(
      "<p>A &lt;b&gt;</p><p>B</p><p>Q?</p><p>A.</p><p>T</p><p>Pas</p><p>S | 70</p><p>&lt;M | &gt; 70</p>",
    );
    expect(
      displayValue("blocks", [
        { type: "rich_text", html: "Pas &amp; boky" },
        { type: "rich_text", html: "Větší" },
      ]),
    ).toBe("<p>Pas &amp; boky</p><p>Větší</p>");
    expect(displayValue("labels", [{ path: "0", label: "Akce & více" }])).toBe(
      "<p>Akce &amp; více</p>",
    );
  });

  it("knows which fields render as HTML and formats amounts", () => {
    expect(isHtml("description_html")).toBe(true);
    expect(isHtml("seo_title")).toBe(false);
    expect(minorToMajor(546)).toBe("5.46");
    expect(minorToMajor(-5)).toBe("-0.05");
  });

  it("names an image's alt text mark like the API", () => {
    expect(altField("0192f0c3-6a5e-7c3d-9a41-1f2e3d4c5b6a")).toBe(
      "alt_0192f0c36a5e7c3d9a411f2e3d4c5b6a",
    );
  });
});

describe("how many AI requests are left this month", () => {
  const used = (tokens_used: number, calls: number) => ({
    provider: "anthropic",
    model: "m",
    month_start: "2026-12-01T00:00:00Z",
    tokens_quota: 2_000_000,
    tokens_used,
    cost_micros: 0,
    by_feature: calls ? [{ feature: "seo", calls, tokens: tokens_used, cost_micros: 0 }] : [],
  });

  it("goes by the average size of this month's requests and does not pretend to be exact", () => {
    expect(requestsLeft(used(47_000, 10))).toBe(410);
    expect(requestsLeft(used(1_000_000, 7))).toBe(7);
  });

  it("knows nothing before the first request and never goes below zero", () => {
    expect(requestsLeft(used(0, 0))).toBeUndefined();
    expect(requestsLeft(used(2_100_000, 10))).toBe(0);
  });
});
