import { describe, expect, it, vi } from "vitest";
import openapi from "../../../../openapi.json";
import type { Schemas } from "./api.ts";
import {
  BUILT_IN_PAGES,
  CATEGORIES,
  type Catalog,
  catalogEntries,
  developerState,
  findEntries,
  hostsOf,
  permissions,
} from "./apps.ts";
import { EVENTS } from "./events.ts";
import { sections } from "./nav.ts";

vi.hoisted(() =>
  Object.assign(globalThis, {
    document: { documentElement: {} },
    localStorage: { getItem: (key: string) => (key === "admin.locale" ? "en" : null) },
  }),
);

const app = (over: Partial<Catalog["apps"][number]>): Catalog["apps"][number] => ({
  slug: "order-notes",
  name: "Order notes",
  tagline: "Writes down every order",
  category: "orders",
  icon_key: null,
  installed: false,
  listed: true,
  suspended: false,
  needs_attention: false,
  ...over,
});
const everything = () => true;
const entries = (apps: Catalog["apps"], canOpen: (path: string) => boolean = everything) =>
  catalogEntries({ apps, built_in: [{ key: "ecomail", on: true }] }, [], canOpen);

describe("what an app may do, in words", () => {
  it("splits seeing from changing and marks personal data", () => {
    const { see, change } = permissions(["orders:write", "products:read"]);
    expect(see.map((p) => p.personal)).toEqual([false, true]);
    expect(change).toHaveLength(1);
    expect(change[0]?.personal).toBe(true);
  });

  it("marks only what the shop has not agreed to yet", () => {
    const { see, change } = permissions(["orders:write", "customers:read"], ["orders:read"]);
    expect(see.map((p) => p.isNew)).toEqual([false, true]);
    expect(change.map((p) => p.isNew)).toEqual([true]);
    expect(permissions(["orders:read"]).see[0]?.isNew).toBe(false);
  });

  it("has words for every scope and event of the server", () => {
    const { see, change } = permissions(openapi.components.schemas.ApiScope.enum);
    for (const { text } of [...see, ...change]) expect(text).toMatch(/\s|[A-Z]/);
    expect(see).toHaveLength(7);
    expect(change).toHaveLength(6);
    expect([...EVENTS].sort()).toEqual(
      [...openapi.components.schemas.AppDraft.properties.events.items.enum].sort(),
    );
  });

  it("names each server once", () => {
    const install_url = "https://notes.example.com/install";
    expect(hostsOf({ install_url, webhook_url: "https://notes.example.com/hook" })).toEqual([
      "notes.example.com",
    ]);
    expect(hostsOf({ install_url, webhook_url: "https://in.example.net/hook" })).toHaveLength(2);
  });
});

describe("the catalog", () => {
  it("knows every category and leads every built-in integration to a page that exists", () => {
    expect([...CATEGORIES].sort()).toEqual([...openapi.components.schemas.AppCategory.enum].sort());
    const pages = sections.flatMap((s) => s.pages.map((p) => p.href));
    for (const page of Object.values(BUILT_IN_PAGES)) expect(pages).toContain(page);
  });

  it("says one thing about an app: the most urgent", () => {
    const labels = (over: Parameters<typeof app>[0]) =>
      entries([app(over)])[0]?.badges.map((b) => b.label);
    expect(labels({})).toEqual([]);
    expect(labels({ installed: true })).toEqual(["Installed"]);
    expect(labels({ installed: true, needs_attention: true })).toEqual(["Needs you"]);
    expect(labels({ installed: true, suspended: true })).toEqual(["Suspended"]);
    expect(labels({ listed: false })).toEqual(["Only in your shop"]);
  });

  it("leaves out what the person may not open", () => {
    const found = entries([app({})], (path) => path !== "/settings/ecomail");
    expect(found.map((e) => e.name)).toEqual(["Order notes"]);
  });

  it("finds by words in any order, without diacritics, inside a category", () => {
    const all = entries([app({ name: "Účetní deník" }), app({ slug: "x", name: "Order notes" })]);
    expect(findEntries(all, "denik ucet", "").map((e) => e.name)).toEqual(["Účetní deník"]);
    expect(findEntries(all, "", "marketing").map((e) => e.key)).toEqual(["ecomail"]);
    expect(findEntries(all, "nothing", "")).toEqual([]);
  });
});

it("tells a developer where the app is", () => {
  const at = (state: string, listed = false, suspended: string | null = null) =>
    developerState({
      latest: { state },
      listed: listed ? {} : null,
      suspended,
    } as Schemas["MyApp"]).label;
  expect(at("draft")).toBe("Draft");
  expect(at("draft", true)).toBe("Changes not sent");
  expect(at("returned")).toBe("Needs changes");
  expect(at("listed", true, "Spam")).toBe("Suspended");
});
