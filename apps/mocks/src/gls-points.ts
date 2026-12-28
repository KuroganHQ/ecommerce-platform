import type { Hono } from "hono";

type Times = [string, string] | [string, string, string, string];

const ALWAYS: Times = ["00:00", "24:00"];
const DAY: Times = ["08:00", "18:00", "12:00", "13:00"];

const point = (
  id: string,
  [city, postalCode, address]: [string, string, string],
  shop?: { name: string; features: string[] },
) => ({
  id,
  name: shop?.name ?? "GLS Parcel Box",
  contact: { countryCode: id.slice(0, 2), postalCode, city, address },
  hours: (shop ? [1, 2, 3, 4, 5] : [1, 2, 3, 4, 5, 6, 7]).map((d) => [d, ...(shop ? DAY : ALWAYS)]),
  features: ["pickup", "delivery", ...(shop?.features ?? ["acceptsOnline"])],
  type: shop ? "parcel-shop" : "parcel-locker",
});

const CASH = ["acceptsCash", "acceptsCard"];
const POINTS = [
  point("CZ11000-PSHOP901", ["Praha 1", "11000", "Vzorová 12"], {
    name: "Vzorová trafika",
    features: CASH,
  }),
  point("CZ11000-PLOCKER901", ["Praha 1", "11000", "Zkušební 771/61"]),
  point("CZ14000-PLOCKER902", ["Praha 4", "14000", "Zkušební 8"]),
  point("CZ60200-PSHOP902", ["Brno", "60200", "Vzorová 3"], {
    name: "Papírnictví Vzor",
    features: CASH,
  }),
  point("CZ25242-PLOCKER903", ["Jesenice", "25242", "Zkušební 155"]),
  ...Array.from({ length: 22 }, (_, i) =>
    point(`CZ70200-PLOCKER${i + 910}`, ["Ostrava", "70200", `Zkušební ${i + 1}`]),
  ),
  point("SK04001-PSHOP901", ["Košice", "04001", "Vzorová 5"], {
    name: "Vzorové potraviny",
    features: CASH,
  }),
  point("SK04001-PSHOP902", ["Košice", "04001", "Vzorová 9"], {
    name: "Vzorová tlač",
    features: ["acceptsOnline"],
  }),
  point("SK81101-PLOCKER901", ["Bratislava", "81101", "Skúšobná 1"]),
  point("HU1117-PSHOP901", ["BUDAPEST XI. KER.", "1117", "Minta utca 1."], {
    name: "Minta bolt",
    features: CASH,
  }),
  point("HU9021-PLOCKER901", ["GYŐR", "9021", "Próba utca 2."]),
];

const closed = new Set<string>();
let down = false;

export function glsPointRoutes(app: Hono) {
  app.get("/gls-points/:file{[a-z]{2}\\.json}", (c) => {
    if (down) return c.text("Bad gateway", 502);
    const country = c.req.param("file").slice(0, 2).toUpperCase();
    const items = POINTS.filter((p) => p.contact.countryCode === country && !closed.has(p.id));
    return c.json({ items });
  });
  app.post("/gls-points/_state", async (c) => {
    const body: unknown = await c.req.json().catch(() => null);
    const state = typeof body === "object" && body !== null ? body : {};
    down = "down" in state && state.down === true;
    closed.clear();
    if ("closed" in state && Array.isArray(state.closed))
      for (const id of state.closed) closed.add(String(id));
    return c.json({ down, closed: [...closed] });
  });
}
