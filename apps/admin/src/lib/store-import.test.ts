import { describe, expect, it } from "vitest";
import {
  feedImporterHref,
  feedPrefill,
  logoAction,
  nameAction,
  productCounts,
  shopUrl,
  waitingImport,
} from "./store-import.ts";

describe("shop address", () => {
  it("adds https:// to a bare domain", () => {
    expect(shopUrl("stara-kocka.cz")).toBe("https://stara-kocka.cz");
    expect(shopUrl("  www.stara-kocka.cz/  ")).toBe("https://www.stara-kocka.cz/");
  });

  it("keeps an explicit scheme so the API decides about http", () => {
    expect(shopUrl("https://stara-kocka.cz/")).toBe("https://stara-kocka.cz/");
    expect(shopUrl("http://mocks:4010/")).toBe("http://mocks:4010/");
  });
});

describe("numbers in the import history", () => {
  const report = { products: 46, new_products: 44, updated_products: 2 };
  const run = (status: string, progress: object, checked: object | null = report) =>
    ({ status, report: checked, progress }) as unknown as Parameters<typeof productCounts>[0];

  it("counts products, not the items they are made of, and accounts for all of them", () => {
    expect(productCounts(run("analyzed", { total: 0, done: 0 }))).toEqual({
      found: 46,
      created: 44,
      updated: 2,
      rest: 0,
    });
    const done = { total: 46, done: 46, created: 43, updated: 2, failed: 1 };
    expect(productCounts(run("applied", done))).toEqual({
      found: 46,
      created: 43,
      updated: 2,
      rest: 1,
    });
    const stopped = { total: 46, done: 10, created: 10, updated: 0, failed: 0 };
    expect(productCounts(run("failed", stopped))?.rest).toBe(36);
    expect(productCounts(run("applying", stopped))?.rest).toBe(0);
    expect(productCounts(run("analyzing", { total: 0, done: 0 }, null))).toBeNull();
  });
});

describe("feed importer link", () => {
  const search = (href: string) => new URL(href, "http://admin.localhost").search;

  it("opens the imports page with the feed form prefilled", () => {
    const href = feedImporterHref({ source: "google", url: "https://x.cz/feed.xml?a=1&b=2" });
    expect(href.startsWith("/imports?")).toBe(true);
    expect(feedPrefill(search(href))).toEqual({
      source: "google",
      url: "https://x.cz/feed.xml?a=1&b=2",
    });
  });

  it("prefills nothing without a feed and falls back to Heureka for an unknown source", () => {
    expect(feedPrefill("")).toBeUndefined();
    expect(feedPrefill("?source=google")).toBeUndefined();
    expect(feedPrefill("?source=store&feed=https%3A%2F%2Fx.cz%2Fh.xml")).toEqual({
      source: "heureka",
      url: "https://x.cz/h.xml",
    });
  });
});

describe("brand suggestion actions", () => {
  it("offers the name only when it differs from the current one", () => {
    expect(nameAction("Stará Kočka", "Moje Kočka")).toBe("apply");
    expect(nameAction("Stará Kočka", "Stará Kočka")).toBe("in_use");
    expect(nameAction(null, "Moje Kočka")).toBeUndefined();
    expect(nameAction("", "Moje Kočka")).toBeUndefined();
  });

  it("offers the logo once it is processed and until the shop shows it", () => {
    const ready = { id: "a", status: "ready" } as const;
    expect(logoAction(ready, { logo_asset_id: null, logo_in_shop: false })).toBe("apply");
    expect(logoAction(ready, { logo_asset_id: "b", logo_in_shop: true })).toBe("apply");
    expect(logoAction(ready, { logo_asset_id: "a", logo_in_shop: true })).toBe("in_use");
    expect(logoAction(ready, { logo_asset_id: "a", logo_in_shop: false })).toBe("apply");
    expect(logoAction({ id: "a", status: "pending" }, undefined)).toBe("processing");
    expect(logoAction({ id: "a", status: "processing" }, undefined)).toBe("processing");
    expect(logoAction({ id: "a", status: "failed" }, undefined)).toBe("failed");
  });
});

describe("an import that waits for its confirmation", () => {
  const run = (id: string, status: "analyzed" | "applied" | "failed") => ({ id, status });

  it("is the newest checked one", () => {
    expect(
      waitingImport([run("3", "failed"), run("2", "analyzed"), run("1", "analyzed")])?.id,
    ).toBe("2");
  });

  it("still waits when a later import finished", () => {
    expect(waitingImport([run("2", "applied"), run("1", "analyzed")])?.id).toBe("1");
    expect(waitingImport([run("1", "applied")])).toBeUndefined();
  });
});
