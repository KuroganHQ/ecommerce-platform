import type { Schemas } from "./api.ts";

export type Collection = Schemas["Collection"];

export function collectionState(c: Collection, now = Date.now()): "open" | "scheduled" | "ended" {
  if (c.ends_at && new Date(c.ends_at).getTime() <= now) return "ended";
  if (c.starts_at && new Date(c.starts_at).getTime() > now) return "scheduled";
  return "open";
}

export function onHomePage(collections: readonly Collection[], now = Date.now()): Collection[] {
  const start = (c: Collection) => new Date(c.starts_at ?? 0).getTime();
  return collections
    .filter((c) => c.kind === "seasonal" && collectionState(c, now) === "open")
    .sort((a, b) => start(b) - start(a) || (a.id < b.id ? -1 : 1));
}
