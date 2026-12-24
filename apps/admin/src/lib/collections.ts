import type { Schemas } from "./api.ts";

export type Collection = Schemas["Collection"];

export function collectionState(c: Collection, now = Date.now()): "open" | "scheduled" | "ended" {
  if (c.ends_at && new Date(c.ends_at).getTime() <= now) return "ended";
  if (c.starts_at && new Date(c.starts_at).getTime() > now) return "scheduled";
  return "open";
}
