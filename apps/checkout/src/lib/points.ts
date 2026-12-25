import type { FoundPoints } from "@platform/storefront-sdk/types";

type Hours = FoundPoints["points"][number]["hours"];

const time = (t: string) => t.replace(/^0(?=\d)/, "");

export function hoursText(hours: Hours, locale: string, nonstop: string): string {
  const weekday = new Intl.DateTimeFormat(locale, { weekday: "short", timeZone: "UTC" });
  const firstMonday = Date.UTC(2024, 0, 1);
  const day = (n: number) => weekday.format(firstMonday + (n - 1) * 24 * 60 * 60 * 1000);
  return hours
    .map(({ first_day, last_day, times }) => {
      const open = times.map(({ from, to }) => `${time(from)}–${time(to)}`).join(", ");
      if (first_day === 1 && last_day === 7 && open === "0:00–24:00") return nonstop;
      const days = first_day === last_day ? day(first_day) : `${day(first_day)}–${day(last_day)}`;
      return `${days} ${open}`;
    })
    .join("; ");
}
