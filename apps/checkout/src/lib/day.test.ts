import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { day, dayAndTime } from "./day";

beforeEach(() => vi.stubEnv("TZ", "UTC"));
afterEach(() => vi.unstubAllEnvs());

test.each([
  ["2026-12-27T22:30:00Z", "27. 12. 2026", "23:30"],
  ["2026-12-27T23:30:00Z", "28. 12. 2026", "0:30"],
  ["2026-07-01T21:30:00Z", "1. 7. 2026", "23:30"],
  ["2026-07-01T22:30:00Z", "2. 7. 2026", "0:30"],
  ["2026-03-28T23:30:00Z", "29. 3. 2026", "0:30"],
  ["2026-03-29T21:30:00Z", "29. 3. 2026", "23:30"],
  ["2026-10-24T22:30:00Z", "25. 10. 2026", "0:30"],
  ["2026-10-25T22:30:00Z", "25. 10. 2026", "23:30"],
  ["2027-01-10T22:59:59.999Z", "10. 1. 2027", "23:59"],
])("%s is on the shop's clock, not the server's", (iso, date, time) => {
  expect(day("cs", iso)).toBe(date);
  expect(dayAndTime("cs", iso)).toBe(`${date} ${time}`);
});
