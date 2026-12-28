import { validRange } from "./analytics.ts";

const DAY_MS = 86_400_000;
const isoDay = (ms: number) => new Date(ms).toISOString().slice(0, 10);

// § 1 and § 2 of the Czech act 245/2000 Sb., § 1 and § 2 of the Slovak act 241/1993 Z. z.
const FIXED_DAYS_OFF = {
  CZ: ["01-01", "05-01", "05-08", "07-05", "07-06", "09-28", "10-28", "11-17"],
  SK: ["01-01", "01-06", "05-01", "05-08", "07-05", "08-29", "09-15", "11-01"],
} as const;
const CHRISTMAS = ["12-24", "12-25", "12-26"] as const;

export type HolidayCountry = keyof typeof FIXED_DAYS_OFF;

function easterSundayUtc(year: number): number {
  const a = year % 19;
  const b = Math.floor(year / 100);
  const c = year % 100;
  const d = b - Math.floor(b / 4) - Math.floor((8 * b + 13) / 25);
  const h = (19 * a + d + 15) % 30;
  const m = Math.floor((a + 11 * h) / 319);
  const l = (2 * (b % 4) + 2 * Math.floor(c / 4) - (c % 4) - h + m + 32) % 7;
  const month = Math.floor((h - m + l + 90) / 25);
  return Date.UTC(year, month - 1, (h - m + l + month + 19) % 32);
}

export function publicHolidays(country: HolidayCountry, year: number): string[] {
  const sunday = easterSundayUtc(year);
  const fixed = [...FIXED_DAYS_OFF[country], ...CHRISTMAS].map((day) => `${year}-${day}`);
  return [...fixed, isoDay(sunday - 2 * DAY_MS), isoDay(sunday + DAY_MS)].sort();
}

export function holidayYears(today: string): number[] {
  const year = Number(today.slice(0, 4));
  return today <= `${year}-${CHRISTMAS[2]}` ? [year, year + 1] : [year + 1];
}

export function daysBetween(from: string, to: string): string[] | undefined {
  const last = to || from;
  if (!validRange(from, last)) return undefined;
  const days: string[] = [];
  for (let ms = Date.parse(from); ms <= Date.parse(last); ms += DAY_MS) days.push(isoDay(ms));
  return days;
}
