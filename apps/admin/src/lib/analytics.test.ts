import { describe, expect, it } from "vitest";
import {
  changeOf,
  dailySeries,
  formatChange,
  groupEvents,
  lastMonth,
  longerRange,
  mainCurrency,
  niceMax,
  presetRange,
  rateDigits,
  resolveRange,
  salesMeasures,
  shopDay,
  validRange,
  visitMeasures,
  vitalRating,
} from "./analytics.ts";

const now = new Date("2026-09-25T22:30:00Z");

describe("date ranges", () => {
  it("presets include both ends and end on the day the merchant sees on the clock", () => {
    expect(presetRange(7, now)).toEqual({ from: "2026-09-20", to: "2026-09-26" });
    expect(presetRange(30, now)).toEqual({ from: "2026-08-28", to: "2026-09-26" });
    const lastDay = (at: string) => presetRange(7, new Date(at)).to;
    expect(lastDay("2026-03-29T00:30:00+01:00")).toBe("2026-03-29");
    expect(lastDay("2026-03-29T23:30:00+02:00")).toBe("2026-03-29");
    expect(lastDay("2026-03-30T00:30:00+02:00")).toBe("2026-03-30");
    expect(lastDay("2026-10-25T00:30:00+02:00")).toBe("2026-10-25");
    expect(lastDay("2026-10-25T23:30:00+01:00")).toBe("2026-10-25");
    expect(lastDay("2026-10-26T00:30:00+01:00")).toBe("2026-10-26");
  });

  it("last month is the whole calendar month before today in the shop", () => {
    const month = (at: string) => lastMonth(new Date(at));
    expect(month("2027-01-15T12:00:00Z")).toEqual({ from: "2026-12-01", to: "2026-12-31" });
    expect(month("2028-03-31T12:00:00Z")).toEqual({ from: "2028-02-01", to: "2028-02-29" });
    expect(month("2026-10-31T23:30:00Z")).toEqual({ from: "2026-10-01", to: "2026-10-31" });
  });

  it("names the day of a moment as the clock on the wall does", () => {
    expect(shopDay("2026-03-28T23:30:00Z")).toBe("2026-03-29");
    expect(shopDay("2026-10-24T21:59:59Z")).toBe("2026-10-24");
    expect(shopDay("2026-10-24T22:00:00Z")).toBe("2026-10-25");
  });

  it("accepts real dates in order, at most 366 days apart", () => {
    expect(validRange("2026-01-01", "2026-01-01")).toBe(true);
    expect(validRange("2025-01-01", "2026-01-02")).toBe(true);
    expect(validRange("2025-01-01", "2026-01-03")).toBe(false);
    expect(validRange("2026-02-01", "2026-01-31")).toBe(false);
    expect(validRange("2026-02-30", "2026-03-01")).toBe(false);
    expect(validRange("", "2026-03-01")).toBe(false);
  });

  it("reads the URL: a valid custom range wins, then the preset, then 30 days", () => {
    expect(resolveRange({ from: "2026-09-01", to: "2026-09-10", range: "7" }, now)).toEqual({
      preset: null,
      from: "2026-09-01",
      to: "2026-09-10",
    });
    expect(resolveRange({ range: "7" }, now)).toEqual({ preset: 7, ...presetRange(7, now) });
    expect(resolveRange({ range: "12", from: "2026-09-10", to: "2026-09-01" }, now)).toEqual({
      preset: 30,
      ...presetRange(30, now),
    });
  });
});

describe("dailySeries", () => {
  it("fills every day of the range with zeros, per currency, sorted", () => {
    const rows = [
      { date: "2026-09-02", currency: "EUR", revenue_minor: 500, orders: 1 },
      { date: "2026-09-01", currency: "CZK", revenue_minor: 1000, orders: 2 },
    ];
    expect(dailySeries(rows, "2026-09-01", "2026-09-03")).toEqual([
      {
        currency: "CZK",
        days: [
          { date: "2026-09-01", revenue_minor: 1000, orders: 2 },
          { date: "2026-09-02", revenue_minor: 0, orders: 0 },
          { date: "2026-09-03", revenue_minor: 0, orders: 0 },
        ],
      },
      {
        currency: "EUR",
        days: [
          { date: "2026-09-01", revenue_minor: 0, orders: 0 },
          { date: "2026-09-02", revenue_minor: 500, orders: 1 },
          { date: "2026-09-03", revenue_minor: 0, orders: 0 },
        ],
      },
    ]);
  });
});

describe("niceMax", () => {
  it("rounds the axis top up to 1, 2, 2.5 or 5 times a power of ten", () => {
    expect(niceMax(0)).toBe(1);
    expect(niceMax(7)).toBe(10);
    expect(niceMax(12)).toBe(20);
    expect(niceMax(2400)).toBe(2500);
    expect(niceMax(26_000)).toBe(50_000);
    expect(niceMax(100)).toBe(100);
  });
});

describe("vitalRating", () => {
  it("uses the Core Web Vitals thresholds (good up to and including the limit)", () => {
    expect(vitalRating("LCP", 2500)).toBe("good");
    expect(vitalRating("LCP", 2501)).toBe("needsImprovement");
    expect(vitalRating("LCP", 4001)).toBe("poor");
    expect(vitalRating("INP", 200)).toBe("good");
    expect(vitalRating("INP", 500)).toBe("needsImprovement");
    expect(vitalRating("INP", 501)).toBe("poor");
    expect(vitalRating("CLS", 0.1)).toBe("good");
    expect(vitalRating("CLS", 0.2)).toBe("needsImprovement");
    expect(vitalRating("CLS", 0.3)).toBe("poor");
    expect(vitalRating("FID", 1)).toBeNull();
  });
});

describe("groupEvents", () => {
  it("groups event types by their prefix, keeping order", () => {
    expect(groupEvents(["order.created", "product.created", "order.paid", "ping"])).toEqual([
      { group: "order", events: ["order.created", "order.paid"] },
      { group: "product", events: ["product.created"] },
      { group: "ping", events: ["ping"] },
    ]);
  });
});

describe("comparison with the period before", () => {
  const sold = (currency: string, orders: number, revenue_minor: number) => ({
    currency,
    orders,
    revenue_minor,
    aov_minor: orders ? Math.floor(revenue_minor / orders) : 0,
  });
  const visits = (page_requests: number, consented_sessions: number, rate: number | null) => ({
    page_requests,
    consented_sessions,
    conversion_rate: rate,
  });

  it("compares the raw numbers, also when they read the same", () => {
    expect(changeOf({ now: 150, before: 100 })).toBeCloseTo(0.5);
    expect(changeOf({ now: 0, before: 100 })).toBe(-1);
    expect(changeOf({ now: 0.0304, before: 0.0296 })).toBeCloseTo(0.027);
    expect(changeOf({ now: 20, before: 0 })).toBeNull();
    expect(changeOf({ now: 20, before: undefined })).toBeNull();
  });

  it("carries a sign except for no change", () => {
    const text = (n: number, locale: string) => formatChange(n, locale).replaceAll("\u00a0", " ");
    expect(text(0.123, "en")).toBe("+12%");
    expect(text(-0.08, "cs")).toBe("-8 %");
    expect(text(0.001, "en")).toBe("0%");
  });

  it("shows sales that fell to zero, per currency", () => {
    expect(salesMeasures([], [sold("CZK", 4, 100_000)])).toEqual([
      {
        currency: "CZK",
        revenue: { now: 0, before: 100_000 },
        orders: { now: 0, before: 4 },
        average: { now: null, before: 25_000 },
      },
    ]);
  });

  it("knows no average for a period without orders", () => {
    const [, euro] = salesMeasures(
      [sold("CZK", 1, 500), sold("EUR", 2, 3_000)],
      [sold("CZK", 1, 400)],
    );
    expect(euro).toEqual({
      currency: "EUR",
      revenue: { now: 3_000, before: 0 },
      orders: { now: 2, before: 0 },
      average: { now: 1_500, before: null },
    });
    expect(changeOf({ now: 1_500, before: null })).toBeNull();
    expect(changeOf({ now: null, before: 25_000 })).toBeNull();
  });

  it("compares sales with nothing when nothing was sold before", () => {
    expect(salesMeasures([sold("CZK", 1, 500)], [])[0]?.revenue).toEqual({
      now: 500,
      before: undefined,
    });
    expect(salesMeasures([], [])).toEqual([]);
  });

  it("shows visits that fell to zero", () => {
    expect(visitMeasures(visits(0, 0, null), visits(900, 200, 0.05))).toEqual({
      pages: { now: 0, before: 900 },
      visits: { now: 0, before: 200 },
      conversion: { now: null, before: 0.05 },
    });
    expect(visitMeasures(visits(0, 0, null), visits(0, 0, null))).toBeUndefined();
    expect(visitMeasures(visits(40, 0, null), visits(0, 0, null))?.pages).toEqual({
      now: 40,
      before: undefined,
    });
  });
});

describe("a longer period", () => {
  it("is the next preset, then a year up to the same day, then nothing", () => {
    expect(longerRange({ preset: 7, ...presetRange(7, now) })).toEqual({ range: "30" });
    expect(longerRange({ preset: 30, ...presetRange(30, now) })).toEqual({ range: "90" });
    expect(longerRange({ preset: 90, ...presetRange(90, now) })).toEqual(presetRange(365, now));
    expect(longerRange({ preset: null, ...presetRange(365, now) })).toBeUndefined();
  });

  it("keeps the end of the dates somebody chose", () => {
    expect(longerRange({ preset: null, from: "2024-02-01", to: "2024-02-10" })).toEqual({
      from: "2024-01-12",
      to: "2024-02-10",
    });
    expect(longerRange({ preset: null, from: "2024-01-01", to: "2024-03-30" })).toEqual({
      from: "2023-04-01",
      to: "2024-03-30",
    });
  });
});

describe("two rates beside each other", () => {
  it("have enough digits to differ when they do", () => {
    expect(rateDigits({ now: 0.0269, before: 0.0272 }, "en")).toBe(2);
    expect(rateDigits({ now: 0.05, before: 0.04 }, "en")).toBe(1);
    expect(rateDigits({ now: 0.05, before: 0.05 }, "en")).toBe(1);
    expect(rateDigits({ now: 0.05, before: null }, "en")).toBe(1);
  });

  it("name their change with a digit more", () => {
    expect(formatChange(0.0269 / 0.0272 - 1, "en", 1)).toBe("-1.1%");
  });
});

it("shows first the currency most orders were in, not the biggest number", () => {
  const sales = (currency: string, orders: number, revenue_minor: number) => ({
    currency,
    orders,
    revenue_minor,
    aov_minor: 0,
  });
  expect(mainCurrency([sales("CZK", 4, 900_000), sales("EUR", 9, 50_000)])).toBe("EUR");
  expect(mainCurrency([])).toBeUndefined();
});
