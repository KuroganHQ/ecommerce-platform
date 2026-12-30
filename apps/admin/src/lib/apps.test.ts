import { describe, expect, it, vi } from "vitest";
import openapi from "../../../../openapi.json";
import type { Schemas } from "./api.ts";
import {
  type AppRevision,
  type Asks,
  askAbout,
  BUILT_IN_PAGES,
  CATEGORIES,
  type Catalog,
  catalogEntries,
  developerState,
  differences,
  eventRows,
  findEntries,
  hostsOf,
  isIn,
  OPERATOR_VIEWS,
  permissions,
  revisionIn,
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

  it("says which events carry personal data, and what it is", () => {
    const table = openapi.components.schemas.AppDraft.properties.events.items["x-personal-data"];
    expect(Object.keys(table)).toEqual(["order.shipped"]);
    for (const event of EVENTS) {
      const [row] = eventRows([event]);
      expect(row?.personal, event).toBe(event in table);
      expect(row?.note !== undefined, event).toBe(event in table);
    }
    expect(eventRows(["order.shipped"])[0]?.note).toMatch(/tracking number/);
  });

  it("names each server once", () => {
    const install_url = "https://notes.example.com/install";
    expect(hostsOf({ install_url, webhook_url: "https://notes.example.com/hook" })).toEqual([
      "notes.example.com",
    ]);
    expect(hostsOf({ install_url, webhook_url: "https://in.example.net/hook" })).toHaveLength(2);
  });
});

describe("what is different in a new version", () => {
  const agreed: Asks = {
    scopes: ["orders:write", "products:read"],
    events: ["order.created", "order.paid"],
    install_url: "https://notes.example.com/install",
    webhook_url: "https://notes.example.com/hook",
  };
  const told = (over: Partial<Asks>) => {
    const asks = { ...agreed, ...over };
    const { see, change } = permissions(asks.scopes, agreed.scopes);
    const added = [...see, ...change, ...eventRows(asks.events, agreed.events)];
    const { gone, address } = differences(asks, agreed);
    return { added: added.filter((row) => row.isNew).length, gone: gone.length, address };
  };

  it("has words for every kind of difference", () => {
    const none = { added: 0, gone: 0, address: undefined };
    expect(told({})).toEqual(none);
    expect(told({ scopes: [...agreed.scopes, "customers:read"] })).toEqual({ ...none, added: 1 });
    expect(told({ scopes: ["orders:write"] })).toEqual({ ...none, gone: 1 });
    expect(told({ scopes: ["orders:read", "products:read"] })).toEqual({ ...none, gone: 1 });
    expect(told({ events: [...agreed.events, "order.shipped"] })).toEqual({ ...none, added: 1 });
    expect(told({ events: ["order.paid"] })).toEqual({ ...none, gone: 1 });
    for (const field of ["install_url", "webhook_url"] as const) {
      expect(told({ [field]: "https://notes.example.com/v2" })).toEqual({
        ...none,
        address: "path",
      });
      expect(told({ [field]: "https://other.example.net/x" })).toEqual({
        ...none,
        address: "server",
      });
    }
  });
});

describe("the operator's cards", () => {
  const latest = { id: "3" } as AppRevision;
  const card = (over: Partial<Schemas["PlatformApp"]>) =>
    ({ latest, waiting: null, listed: null, suspended: null, ...over }) as Schemas["PlatformApp"];

  it("shows a suspended app whatever the state of its versions", () => {
    const lost = card({ suspended: "Spam" });
    expect(OPERATOR_VIEWS.filter((view) => isIn(view, lost))).toEqual(["suspended"]);
    expect(revisionIn("suspended", lost)).toBe(latest);
  });

  it("asks about the app by the name on the card that was clicked", () => {
    const [draft, waiting, listed] = [
      { name: "New name, not sent yet" },
      { name: "Name to approve" },
      { name: "Name in the catalog" },
    ] as [AppRevision, AppRevision, AppRevision];
    const app = card({ latest: draft, waiting, listed });
    expect(askAbout("listed", app, "suspend").name).toBe("Name in the catalog");
    expect(askAbout("waiting", app, "suspend").name).toBe("Name to approve");
    expect(askAbout("suspended", { ...app, suspended: "Spam" }, "allow").name).toBe(
      "Name in the catalog",
    );
    expect(askAbout("suspended", card({ latest: draft }), "allow").name).toBe(draft.name);
  });

  it("shows the waiting version to decide about and the listed one in the catalog", () => {
    const [waiting, listed] = [{ id: "2" }, { id: "1" }] as [AppRevision, AppRevision];
    const both = card({ waiting, listed });
    expect(OPERATOR_VIEWS.filter((view) => isIn(view, both))).toEqual(["waiting", "listed"]);
    expect(revisionIn("waiting", both)).toBe(waiting);
    expect(revisionIn("listed", both)).toBe(listed);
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
