import { expect, test } from "vitest";
import { hoursText } from "./pickup-points.ts";

test("opening hours of a pickup point in one line", () => {
  const morning = { from: "08:30", to: "12:00" };
  const week = { first_day: 1, last_day: 5, times: [morning, { from: "13:00", to: "18:00" }] };
  const saturday = { first_day: 6, last_day: 6, times: [morning] };
  expect(hoursText([week, saturday], "cs", "nonstop")).toBe(
    "po–pá 8:30–12:00, 13:00–18:00; so 8:30–12:00",
  );
  const always = { first_day: 1, last_day: 7, times: [{ from: "00:00", to: "24:00" }] };
  expect(hoursText([always], "cs", "nonstop")).toBe("nonstop");
});
