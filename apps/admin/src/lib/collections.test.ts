import { describe, expect, it } from "vitest";
import { type Collection, collectionState, onHomePage } from "./collections.ts";

const now = Date.parse("2026-12-23T12:00:00Z");
const collection = (id: string, patch: Partial<Collection>): Collection => ({
  id,
  name: id,
  title_i18n: {},
  kind: "seasonal",
  active: true,
  starts_at: "2026-12-01T00:00:00Z",
  ends_at: "2027-01-01T00:00:00Z",
  product_ids: [],
  created_at: "",
  updated_at: "",
  ...patch,
});

describe("onHomePage", () => {
  it("lists the open seasonal collections, the one that started last first", () => {
    const all = [
      collection("winter", {}),
      collection("manual", { kind: "manual", starts_at: null, ends_at: null }),
      collection("spring", { starts_at: "2027-03-01T00:00:00Z", ends_at: "2027-05-01T00:00:00Z" }),
      collection("autumn", { starts_at: "2026-09-01T00:00:00Z", ends_at: "2026-12-01T00:00:00Z" }),
      collection("gifts", { starts_at: "2026-12-10T00:00:00Z" }),
      collection("advent", { starts_at: "2026-12-10T00:00:00Z" }),
    ];
    expect(onHomePage(all, now).map((c) => c.id)).toEqual(["advent", "gifts", "winter"]);
  });
});

describe("collectionState", () => {
  it("is open from its start until its end", () => {
    expect(collectionState(collection("a", {}), now)).toBe("open");
    expect(collectionState(collection("a", { ends_at: "2026-12-23T12:00:00Z" }), now)).toBe(
      "ended",
    );
    expect(collectionState(collection("a", { starts_at: "2026-12-24T00:00:00Z" }), now)).toBe(
      "scheduled",
    );
  });
});
