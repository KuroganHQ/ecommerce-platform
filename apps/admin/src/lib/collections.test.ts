import { describe, expect, it } from "vitest";
import { type Collection, collectionState, homeCounts } from "./collections.ts";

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

describe("what the home page shows of the seasonal collections", () => {
  const older = collection("older", { product_ids: ["mug", "bag"] });
  const newer = collection("newer", {
    starts_at: "2026-12-10T00:00:00Z",
    product_ids: ["bag", "tee"],
  });
  const planned = collection("planned", {
    starts_at: "2026-12-30T00:00:00Z",
    product_ids: ["mug"],
  });
  const manual = collection("manual", { kind: "manual", product_ids: ["mug"] });

  it("counts a shared product for the newest collection only", () => {
    const counts = homeCounts([older, newer, planned, manual], ["bag", "tee", "mug"], now);
    expect([...counts]).toEqual([
      ["newer", 2],
      ["older", 1],
    ]);
  });

  it("says zero for an open collection whose products are not there", () => {
    expect([...homeCounts([newer], ["mug"], now)]).toEqual([["newer", 0]]);
  });
});
