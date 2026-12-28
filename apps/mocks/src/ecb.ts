import type { Hono } from "hono";
import { DAY, easter, pragueToday } from "./cnb.ts";

/** ECB Data Portal, `EXR` dataflow as CSV. Mock publishes at 00:00; the real ECB around 16:00 CET. */
const CLOSED = new Set(["1-1", "5-1", "12-25", "12-26"]);
const RATES = new Map([
  ["CZK", 24.305],
  ["DKK", 7.4612],
  ["HUF", 384.52],
  ["PLN", 4.2551],
  ["RON", 4.9794],
  ["SEK", 11.0425],
]);

function publishes(date: Date): boolean {
  const sunday = easter(date.getUTCFullYear()).getTime();
  return (
    ![0, 6].includes(date.getUTCDay()) &&
    !CLOSED.has(`${date.getUTCMonth() + 1}-${date.getUTCDate()}`) &&
    date.getTime() !== sunday - 2 * DAY &&
    date.getTime() !== sunday + DAY
  );
}

function parseDay(value: string | undefined): number {
  return /^\d{4}-\d{2}-\d{2}$/.test(value ?? "") ? Date.parse(`${value}T00:00:00Z`) : Number.NaN;
}

export function ecbRoutes(app: Hono) {
  app.get("/ecb/EXR/:series", (c) => {
    const currency = /^D\.([A-Z]{3})\.EUR\.SP00\.A$/.exec(c.req.param("series"))?.[1] ?? "";
    const base = RATES.get(currency);
    const start = parseDay(c.req.query("startPeriod"));
    const end = Math.min(parseDay(c.req.query("endPeriod")), pragueToday().getTime());
    if (Number.isNaN(start) || Number.isNaN(end) || end - start > 366 * DAY)
      return c.text("Invalid period", 400);
    const rows: string[] = [];
    for (let day = start; base !== undefined && day <= end; day += DAY) {
      const date = new Date(day);
      if (!publishes(date)) continue;
      const rate = base + (date.getUTCDate() % 7) / 1000;
      rows.push(
        `EXR.D.${currency}.EUR.SP00.A,D,${currency},EUR,SP00,A,${date.toISOString().slice(0, 10)},${Number(rate.toFixed(5))}`,
      );
    }
    if (rows.length === 0) return c.text("No results found.", 404);
    c.header("content-type", "text/csv");
    return c.body(
      `KEY,FREQ,CURRENCY,CURRENCY_DENOM,EXR_TYPE,EXR_SUFFIX,TIME_PERIOD,OBS_VALUE\r\n${rows.join("\r\n")}\r\n`,
    );
  });
}
