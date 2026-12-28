import { expect, test } from "vitest";
import { hoursText } from "./points.ts";

const open = (first_day: number, last_day: number, ...times: [string, string][]) => ({
  first_day,
  last_day,
  times: times.map(([from, to]) => ({ from, to })),
});

test("opening hours name the days in the shopper's language", () => {
  const shop = [open(1, 5, ["08:30", "12:00"], ["13:00", "18:00"]), open(6, 6, ["09:00", "12:00"])];
  expect(hoursText(shop, "cs-CZ", "nonstop")).toBe("po–pá 8:30–12:00, 13:00–18:00; so 9:00–12:00");
  expect(hoursText(shop, "sk-SK", "nonstop")).toBe("po–pi 8:30–12:00, 13:00–18:00; so 9:00–12:00");
  expect(hoursText(shop, "en", "24/7")).toBe("Mon–Fri 8:30–12:00, 13:00–18:00; Sat 9:00–12:00");
});

test("a point that never closes says so in one word", () => {
  expect(hoursText([open(1, 7, ["00:00", "24:00"])], "cs-CZ", "nonstop")).toBe("nonstop");
  expect(hoursText([open(1, 6, ["00:00", "24:00"])], "en", "24/7")).toBe("Mon–Sat 0:00–24:00");
  expect(hoursText([], "en", "24/7")).toBe("");
});
