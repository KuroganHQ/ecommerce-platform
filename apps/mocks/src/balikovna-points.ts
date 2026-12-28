import type { Hono } from "hono";

const DAYS = ["Pondělí", "Úterý", "Středa", "Čtvrtek", "Pátek", "Sobota", "Neděle"];
type Span = [string, string];
interface Point {
  id: string;
  name: string;
  address: string;
  kind: "pošta" | "balíkovna partner" | "balíkovna-BOX";
  town: string;
  week: Span[][];
}

const office = DAYS.map((_, i): Span[] =>
  i > 4
    ? []
    : [
        ["08:00", "12:00"],
        ["13:00", "18:00"],
      ],
);
const nonstop = DAYS.map((): Span[] => [["00:00", "23:59"]]);

/** Invented points in the format of http://napostu.ceskaposta.cz/vystupy/balikovny.xml. */
const POINTS: Point[] = [
  {
    id: "10002",
    name: "Praha 10 Květinářství & dárky",
    address: "Vzorová 485/63, Vršovice, 10100, Praha 10",
    kind: "balíkovna partner",
    town: "Praha",
    week: office,
  },
  {
    id: "10008",
    name: "Praha 10 BOX Zkušební",
    address: "Zkušební 12, Vinohrady, 10000, Praha 10",
    kind: "balíkovna-BOX",
    town: "Praha",
    week: nonstop,
  },
  {
    id: "60200",
    name: "Brno 2",
    address: "Vzorová 5, 60200, Brno",
    kind: "pošta",
    town: "Brno",
    week: office,
  },
  ...Array.from(
    { length: 22 },
    (_, i): Point => ({
      id: String(70300 + i),
      name: `Ostrava BOX ${i + 1}`,
      address: `Zkušební ${i + 1}, 70200, Ostrava`,
      kind: "balíkovna-BOX",
      town: "Ostrava",
      week: nonstop,
    }),
  ),
];
const closed = new Set<string>();
let down = false;

export const isListed = (id: unknown) => POINTS.some((p) => p.id === id && !closed.has(p.id));

const text = (value: string) => value.replace(/&/g, "&amp;").replace(/</g, "&lt;");
const span = ([from, to]: Span) => `<od_do><od>${from}</od><do>${to}</do></od_do>`;
const day = (name: string, i: number, week: Span[][]) =>
  `<den name="${name}">${(week[i] ?? []).map(span).join("")}</den>`;
const row = (p: Point) => `    <row>
        <PSC>${p.id}</PSC>
        <NAZEV>${text(p.name)}</NAZEV>
        <ADRESA>${text(p.address)}</ADRESA>
        <TYP>${p.kind}</TYP>
        <OTEV_DOBY>${DAYS.map((name, i) => day(name, i, p.week)).join("")}</OTEV_DOBY>
        <OBEC>${text(p.town)}</OBEC>
        <STAV/>
    </row>
`;

export function balikovnaPointRoutes(app: Hono) {
  app.get("/balikovna-points/balikovny.xml", (c) => {
    if (down) return c.text("Bad gateway", 502);
    const rows = POINTS.filter((p) => !closed.has(p.id)).map(row);
    const list = `<?xml version="1.0" encoding="UTF-8"?><zv xmlns="http://www.cpost.cz/schema/aict/zv_2">\n${rows.join("")}</zv>\n`;
    return c.body(list, 200, { "content-type": "application/xml" });
  });
  app.post("/balikovna-points/_state", async (c) => {
    const body: unknown = await c.req.json().catch(() => null);
    const state = typeof body === "object" && body !== null ? body : {};
    down = "down" in state && state.down === true;
    closed.clear();
    if ("closed" in state && Array.isArray(state.closed))
      for (const id of state.closed) closed.add(String(id));
    return c.json({ down, closed: [...closed] });
  });
}
