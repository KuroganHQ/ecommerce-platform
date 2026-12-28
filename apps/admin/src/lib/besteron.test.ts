import { expect, it } from "vitest";
import { BESTERON_METHODS, ticked, withTick } from "./besteron.ts";

it("adds and takes back one method and leaves the others", () => {
  expect(ticked("")).toEqual([]);
  expect(withTick("", "CARD", true)).toBe("CARD");
  expect(withTick("CARD,TATRSKBX", "GIBACZPX", true)).toBe("CARD,TATRSKBX,GIBACZPX");
  expect(withTick("CARD,TATRSKBX", "CARD", true)).toBe("TATRSKBX,CARD");
  expect(withTick("CARD,TATRSKBX", "CARD", false)).toBe("TATRSKBX");
});

it("offers each documented method once", () => {
  const codes = Object.values(BESTERON_METHODS).flatMap((group) => Object.keys(group));
  expect(codes).toHaveLength(16);
  expect(new Set(codes).size).toBe(16);
});
