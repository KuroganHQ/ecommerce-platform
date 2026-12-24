import type { Schemas } from "./api.ts";

export type Collection = Schemas["Collection"];

export function collectionState(c: Collection, now = Date.now()): "open" | "scheduled" | "ended" {
  if (c.ends_at && new Date(c.ends_at).getTime() <= now) return "ended";
  if (c.starts_at && new Date(c.starts_at).getTime() > now) return "scheduled";
  return "open";
}

export function homeCounts(
  items: readonly Collection[],
  shown: readonly string[],
  now = Date.now(),
): Map<string, number> {
  const left = new Set(shown);
  const started = (c: Collection) => new Date(c.starts_at ?? 0).getTime();
  return new Map(
    items
      .filter((c) => c.kind === "seasonal" && collectionState(c, now) === "open")
      .sort((a, b) => started(b) - started(a) || a.id.localeCompare(b.id))
      .map((c) => [c.id, c.product_ids.filter((id) => left.delete(id)).length]),
  );
}
