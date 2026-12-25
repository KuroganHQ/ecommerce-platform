import type { Hono } from "hono";

const day = (n: number, times: [string, string, string?, string?]) => ({
  day: n,
  openMorning: times[0],
  closeMorning: times[1],
  openAfternoon: times[2] ?? "",
  closeAfternoon: times[3] ?? "",
});
const week = (work: [string, string, string?, string?], weekend: [string, string]) =>
  [1, 2, 3, 4, 5, 6, 7].map((n) => day(n, n > 5 ? weekend : work));

/** Invented points in the format of https://pickup.dpd.cz/integrace/. */
const point = (
  id: string,
  [city, postcode, street, house_number]: [string, string, string, string],
  shop?: { company: string; cash?: boolean },
) => ({
  id,
  company: shop?.company ?? "DPD Pickup Box",
  street,
  house_number,
  city,
  postcode,
  country_id: id.startsWith("SK") ? 703 : 203,
  pickup_network_type: shop ? "pickup_point" : "dpd_box",
  pickup_allowed: 1,
  cod_allowed: shop?.cash === false ? 0 : 1,
  cardpayment_allowed: shop ? 1 : 0,
  hours: shop
    ? week(["08:00", "12:00", "13:00", "17:30"], ["", ""])
    : week(["00:00", "23:59"], ["00:00", "23:59"]),
});

const POINTS = [
  point("CZ90001", ["Praha 1", "11000", "Vzorová", "67/3"], { company: "Vzorové květinářství" }),
  point("CZ90002", ["Praha 1", "11000", "Zkušební", "12"]),
  point("CZ90003", ["Brno", "60200", "Vzorová", "5"], { company: "Bez dobírky", cash: false }),
  point("CZ90004", ["Jesenice", "25242", "Zkušební", ""]),
  ...Array.from({ length: 22 }, (_, i) =>
    point(`CZ90${i + 100}`, ["Ostrava", "70200", "Zkušební", String(i + 1)]),
  ),
  point("SK90001", ["KOŠICE", "04001", "VZOROVÁ", "5"], { company: "Vzorové potraviny" }),
  point("SK90002", ["KOŠICE", "04001", "SKÚŠOBNÁ", "8"]),
  point("SK90003", ["BRATISLAVA", "81101", "SKÚŠOBNÁ", "1"]),
];
const closed = new Set<string>();
let down = false;

export const isListed = (id: unknown, country: unknown) =>
  POINTS.some((p) => p.id === id && p.id.startsWith(String(country)) && !closed.has(p.id));

export function dpdCzPointRoutes(app: Hono) {
  app.get("/dpd-cz-points/get-all", (c) => {
    if (down) return c.text("Bad gateway", 502);
    const country = c.req.query("country") ?? "203";
    const items = POINTS.filter((p) => String(p.country_id) === country && !closed.has(p.id));
    return c.json({ status: "ok", code: 200, count: items.length, data: { items } });
  });
  app.get("/dpd-cz-points/GetParcelShopById", (c) => {
    if (down) return c.text("Bad gateway", 502);
    const abroad = c.req.query("crossboarder") === "1";
    const data = POINTS.find(
      (p) => p.id === c.req.query("id") && !closed.has(p.id) && (abroad || p.country_id === 203),
    );
    return data
      ? c.json({ status: "ok", code: 200, data })
      : c.json({ status: "error", code: 404, message: "Parcel shop not found" });
  });
  app.post("/dpd-cz-points/_state", async (c) => {
    const body: unknown = await c.req.json().catch(() => null);
    const state = typeof body === "object" && body !== null ? body : {};
    down = "down" in state && state.down === true;
    closed.clear();
    if ("closed" in state && Array.isArray(state.closed))
      for (const id of state.closed) closed.add(String(id));
    return c.json({ down, closed: [...closed] });
  });
}
