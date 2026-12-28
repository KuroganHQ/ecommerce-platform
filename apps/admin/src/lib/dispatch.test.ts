import { expect, test } from "vitest";
import { daysBetween, holidayYears, publicHolidays } from "./dispatch.ts";

test("Czech days off in 2027, Easter included", () => {
  expect(publicHolidays("CZ", 2027)).toEqual([
    "2027-01-01",
    "2027-03-26",
    "2027-03-29",
    "2027-05-01",
    "2027-05-08",
    "2027-07-05",
    "2027-07-06",
    "2027-09-28",
    "2027-10-28",
    "2027-11-17",
    "2027-12-24",
    "2027-12-25",
    "2027-12-26",
  ]);
});

test("Slovak days off in 2027: 8 May and 15 September are back, three state holidays are workdays", () => {
  expect(publicHolidays("SK", 2027)).toEqual([
    "2027-01-01",
    "2027-01-06",
    "2027-03-26",
    "2027-03-29",
    "2027-05-01",
    "2027-05-08",
    "2027-07-05",
    "2027-08-29",
    "2027-09-15",
    "2027-11-01",
    "2027-12-24",
    "2027-12-25",
    "2027-12-26",
  ]);
});

test("Easter Monday follows the moon", () => {
  const monday = (year: number) => publicHolidays("CZ", year)[2];
  expect([2028, 2029, 2030, 2035, 2038].map(monday)).toEqual([
    "2028-04-17",
    "2029-04-02",
    "2030-04-22",
    "2035-03-26",
    "2038-04-26",
  ]);
});

test("only years with a holiday ahead are offered", () => {
  expect(holidayYears("2026-12-26")).toEqual([2026, 2027]);
  expect(holidayYears("2026-12-28")).toEqual([2027]);
});

test("a closed period is every day of it", () => {
  expect(daysBetween("2027-02-27", "2027-03-02")).toEqual([
    "2027-02-27",
    "2027-02-28",
    "2027-03-01",
    "2027-03-02",
  ]);
  expect(daysBetween("2027-02-27", "")).toEqual(["2027-02-27"]);
  expect(daysBetween("2027-03-02", "2027-02-27")).toBeUndefined();
  expect(daysBetween("", "2027-02-27")).toBeUndefined();
  expect(daysBetween("2027-01-01", "2029-01-01"), "longer than a year").toBeUndefined();
});
