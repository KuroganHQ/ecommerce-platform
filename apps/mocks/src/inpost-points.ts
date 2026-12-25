import type { Hono } from "hono";

/**
 * Stand-in for InPost's points, written from https://dokumentacja-inpost.atlassian.net/wiki/spaces/PL
 * (pages 18153493, 18153470, 46465025).
 */
const TOKEN = "demo-inpost";
const COLLECT = ["parcel", "parcel_collect", "parcel_send"];

type Place = [city: string, postCode: string, street: string, number: string];
interface Kind {
  shop?: string;
  pays?: boolean;
  collects?: boolean;
  needsApp?: boolean;
}

const point = (
  name: string,
  [city, post_code, street, building_number]: Place,
  { shop, pays = true, collects = true, needsApp = false }: Kind = {},
) => ({
  name,
  display_name: `InPost ${shop ? "PaczkoPunkt" : "Paczkomat"} ${name}`,
  type: collects ? ["parcel_locker", ...(shop ? ["pop"] : [])] : ["pop"],
  status: "Operating",
  distance: null as number | null,
  location_description: shop ?? "Przy sklepie Wzorcowym",
  opening_hours: shop ? "PN-PT 10-18 SB 10-14" : "24/7",
  address: { line1: `${street} ${building_number}`, line2: `${post_code} ${city}` },
  address_details: { city, post_code, street, building_number, flat_number: null },
  functions: collects ? COLLECT : ["parcel_send"],
  partner_id: shop ? (collects ? 33 : 30) : 0,
  payment_available: pays,
  payment_type: { "0": "Payments are not supported" },
  physical_type_mapped: needsApp ? "006" : "004",
  physical_type_description: needsApp
    ? "Appkomat InPost – swoją paczkę odbierzesz wygodniej z aplikacją InPost"
    : null,
});

const points = [
  point("WAW902APP", ["Warszawa", "00-728", "Testowa", "8"], { needsApp: true }),
  point("WAW901M", ["Warszawa", "00-718", "Wzorcowa", "87A"]),
  point("POP-WAW902", ["Warszawa", "00-732", "Próbna", "10"], { shop: "WZÓR", pays: false }),
  point("POP-WAW903", ["Warszawa", "00-732", "Próbna", "12"], { shop: "TEST", collects: false }),
  point("WAW904M", ["Warszawa", "02-677", "Długa", "12"]),
  point("KRA901M", ["Kraków", "30-624", "Wzorcowa", "130"]),
  ...Array.from({ length: 24 }, (_, i) =>
    point(`LOD${i + 901}M`, ["Łódź", "90-001", "Testowa", `${i + 1}`]),
  ),
];

const digits = (postCode: string) => Number(postCode.replace("-", ""));
const metres = (a: string, b: string) => Math.abs(digits(a) - digits(b)) * 100;
let down = false;

export function targetRefused(name: string) {
  const target = points.find((p) => p.name === name);
  if (!target) return "does_not_exist";
  return target.functions.includes("parcel_collect") ? undefined : "invalid_box_machine_function";
}

export function inpostPointRoutes(app: Hono) {
  app.get("/inpost-points/v1/points", (c) => {
    if (down) return c.text("Bad gateway", 502);
    if (c.req.header("authorization") !== `Bearer ${TOKEN}`)
      return c.json({ status: 401, error: "token_invalid", details: null }, 401);
    const asked = (key: string) => c.req.query(key)?.split(",");
    const near = c.req.query("relative_post_code");
    const collecting = asked("type")?.includes("parcel_locker") ?? false;
    const found = points
      .filter((p) => !collecting || (p.type.includes("parcel_locker") && p.status === "Operating"))
      .filter((p) => asked("name")?.includes(p.name) ?? true)
      .filter((p) => asked("city")?.includes(p.address_details.city) ?? true)
      .map((p) => (near ? { ...p, distance: metres(p.address_details.post_code, near) } : p))
      .filter((p) => (p.distance ?? 0) <= Number(c.req.query("max_distance") ?? 10_000));
    if (c.req.query("sort_by") === "distance_to_relative_point")
      found.sort((a, b) => (a.distance ?? 0) - (b.distance ?? 0));
    const all = near ? found.slice(0, Number(c.req.query("limit") ?? found.length)) : found;
    const page = Number(c.req.query("page") ?? 1);
    const per_page = Math.min(Number(c.req.query("per_page") ?? 25), 500);
    return c.json({
      count: all.length,
      page,
      per_page,
      total_pages: Math.ceil(all.length / per_page),
      items: all.slice((page - 1) * per_page, page * per_page),
    });
  });
  app.post("/inpost-points/_down", async (c) => {
    down = (await c.req.json()).down === true;
    return c.json({ down });
  });
  app.post("/inpost-points/_points/:name", async (c) => {
    const known = points.find((p) => p.name === c.req.param("name"));
    if (!known) return c.json({ error: "Unknown point" }, 404);
    known.status = String((await c.req.json()).status);
    return c.json(known);
  });
}
