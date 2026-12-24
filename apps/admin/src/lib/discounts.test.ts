import { describe, expect, it } from "vitest";
import { discountState, discountWhen } from "./discounts.ts";

const now = new Date(2026, 11, 23, 12, 0);
const at = (day: number, hour = 12) => new Date(2026, 11, day, hour, 0).toISOString();

describe("state of a sale or coupon", () => {
  it("follows its dates", () => {
    expect(discountState({}, now)).toBe("running");
    expect(discountState({ starts_at: at(24) }, now)).toBe("scheduled");
    expect(discountState({ starts_at: at(1), ends_at: at(24) }, now)).toBe("running");
    expect(discountState({ starts_at: at(1), ends_at: at(23, 12) }, now)).toBe("ended");
  });
  it("a coupon out of uses no longer works, unless it ended anyway", () => {
    expect(discountState({ usage_limit: 5, used_count: 4 }, now)).toBe("running");
    expect(discountState({ usage_limit: 5, used_count: 5 }, now)).toBe("used_up");
    expect(discountState({ usage_limit: 5, used_count: 5, ends_at: at(1) }, now)).toBe("ended");
  });
});

describe("when it changes", () => {
  it("counts the last two weeks in calendar days, later ends are dates", () => {
    expect(discountWhen({ ends_at: at(26, 1) }, now)).toEqual({ key: "endsIn", days: 3 });
    expect(discountWhen({ ends_at: at(23, 23) }, now)).toEqual({ key: "endsToday" });
    const later = new Date(2027, 1, 1).toISOString();
    expect(discountWhen({ ends_at: later }, now)).toEqual({ key: "endsOn", date: later });
  });
  it("has nothing to add when the uses ran out", () => {
    const usedUp = { usage_limit: 5, used_count: 5, ends_at: at(26) };
    expect(discountWhen(usedUp, now)).toBeUndefined();
  });
  it("says when it starts or ended, and that it has no end", () => {
    expect(discountWhen({ starts_at: at(28), ends_at: at(30) }, now)).toEqual({
      key: "startsOn",
      date: at(28),
    });
    expect(discountWhen({ ends_at: at(20) }, now)).toEqual({ key: "endedOn", date: at(20) });
    expect(discountWhen({ starts_at: at(1) }, now)).toEqual({ key: "noEnd" });
  });
});
