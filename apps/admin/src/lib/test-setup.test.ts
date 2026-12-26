import { expect, it } from "vitest";
import type { Schemas } from "./api.ts";
import { type Planned, stillNeeded } from "./test-setup.ts";

const hero = { title: { cs: "Léto" } };
const other: Schemas["Experiment"] = {
  id: "0190a0b0-0000-7000-8000-000000000001",
  name: "home",
  version: 1,
  status: "stopped",
  change: { kind: "component" },
  created_at: "2026-09-30T12:00:00Z",
};
const home = (draft: unknown): Schemas["HomeEditor"] =>
  ({ hero, sections: [], draft }) as unknown as Schemas["HomeEditor"];
const draft = (title: string) => ({ id: "d", hero: { title: { cs: title } }, sections: [] });

const free = { tests: [other], cookiePageReady: true };
const ready: Planned = { kind: "home", home: home(draft("Zima")) };
const needs = (plan: Planned, shop: Parameters<typeof stillNeeded>[1] = free) =>
  stillNeeded(plan, shop).map(({ key }) => key);

it("needs nothing when the shop and the change are ready", () => {
  expect(needs(ready)).toEqual([]);
  expect(needs({ kind: "hero", texts: { copy: hero } })).toEqual([]);
  expect(needs({ kind: "theme", version: "v2" })).toEqual([]);
  expect(needs({ kind: "prepared" })).toEqual([]);
});

it("says what the shop still needs, and lets the test be prepared meanwhile", () => {
  const running = { ...other, status: "running" as const };
  const found = stillNeeded(ready, { tests: [running], cookiePageReady: false });
  expect(found).toEqual([
    { key: "running", href: `/experiments/${other.id}`, later: true },
    { key: "cookies", href: "/content/legal", later: true },
  ]);
});

it("does not guess before the shop answered", () => {
  expect(needs(ready, { tests: undefined, cookiePageReady: undefined })).toEqual([]);
});

it.each<[string, Planned, string, string | undefined]>([
  ["a home page without a draft", { kind: "home", home: home(null) }, "noDraft", "/home-page"],
  ["the same home page", { kind: "home", home: home(draft("Léto")) }, "sameHome", "/home-page"],
  [
    "a live page changed since",
    { kind: "prepared", homeChanged: true },
    "homeChanged",
    "/home-page",
  ],
  ["no text", { kind: "hero", texts: { copy: undefined } }, "noText", undefined],
  [
    "a text missing in a language",
    { kind: "hero", texts: { missing: { sk: {} } } },
    "missingText",
    undefined,
  ],
  ["no other version of the theme", { kind: "theme", version: "" }, "noVersion", "/themes"],
])("stops %s", (_, plan, key, href) => {
  expect(stillNeeded(plan, free)).toEqual([{ key, href, later: false }]);
});
