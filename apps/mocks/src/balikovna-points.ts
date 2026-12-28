import { crc32, deflateRawSync } from "node:zlib";
import type { Hono } from "hono";

const DAYS = ["PO", "UT", "ST", "CT", "PA", "SO", "NE"];
type Span = [string, string];
interface Point {
  id: string;
  name: string;
  address: string;
  kind: "pošta" | "balíkovna partner" | "balíkovna-BOX";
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

/** Invented points in the format of "Seznam Balíkoven – uložení balíků" on https://www.balikovna.cz/cs/ke-stazeni. */
const POINTS: Point[] = [
  {
    id: "10002",
    name: "Praha 10 Květinářství & dárky",
    address: "Vzorová 485/63, Vršovice, 10100, Praha",
    kind: "balíkovna partner",
    week: office,
  },
  {
    id: "10008",
    name: "Praha 10 BOX Zkušební",
    address: "Zkušební 12, Vinohrady, 10000, Praha",
    kind: "balíkovna-BOX",
    week: nonstop,
  },
  {
    id: "60200",
    name: "Brno 2",
    address: "Vzorová 5, 60200, Brno",
    kind: "pošta",
    week: office,
  },
  ...Array.from(
    { length: 22 },
    (_, i): Point => ({
      id: String(70300 + i),
      name: `Ostrava BOX ${i + 1}`,
      address: `Zkušební ${i + 1}, 70200, Ostrava`,
      kind: "balíkovna-BOX",
      week: nonstop,
    }),
  ),
];
const closed = new Set<string>();
let down = false;
let holdMs = 0;

export const isListed = (id: unknown) => POINTS.some((p) => p.id === id && !closed.has(p.id));

const HOURS = DAYS.flatMap((day) => [1, 2, 3].flatMap((n) => [`${day}_OD${n}`, `${day}_DO${n}`]));
const HEADER = ["PSC", "NAZEV", "ADRESA", "TYP", ...HOURS, "SOUR_X", "SOUR_Y"];
const hours = (spans: Span[]) => [0, 1, 2].flatMap((i) => spans[i] ?? ["", ""]);
const row = (p: Point) => [p.id, p.name, p.address, p.kind, ...p.week.flatMap(hours), "", ""];

const decoder = new TextDecoder("windows-1250");
const CODES = new Map(Array.from({ length: 256 }, (_, i) => [decoder.decode(Buffer.of(i)), i]));
const encoded = (text: string) => Buffer.from([...text].map((c) => CODES.get(c) ?? 63));

function zipped(name: string, content: Buffer) {
  const packed = deflateRawSync(content);
  const entry = Buffer.alloc(26);
  entry.writeUInt16LE(20, 0);
  entry.writeUInt16LE(8, 4);
  entry.writeUInt16LE(0x21, 8);
  entry.writeUInt32LE(crc32(content), 10);
  entry.writeUInt32LE(packed.length, 14);
  entry.writeUInt32LE(content.length, 18);
  entry.writeUInt16LE(name.length, 22);
  const file = Buffer.concat([Buffer.from("PK\x03\x04"), entry, Buffer.from(name), packed]);
  const more = Buffer.alloc(14);
  const directory = [Buffer.from("PK\x01\x02\x14\0"), entry, more, Buffer.from(name)];
  const end = Buffer.alloc(18);
  end.writeUInt16LE(1, 4);
  end.writeUInt16LE(1, 6);
  end.writeUInt32LE(Buffer.concat(directory).length, 8);
  end.writeUInt32LE(file.length, 12);
  return Buffer.concat([file, ...directory, Buffer.from("PK\x05\x06"), end]);
}

export function balikovnaPointRoutes(app: Hono) {
  app.get("/balikovna-points/ZV_BALIKOVNY.zip", async (c) => {
    if (holdMs) await new Promise((resolve) => setTimeout(resolve, holdMs));
    if (down) return c.text("Bad gateway", 502);
    const rows = POINTS.filter((p) => !closed.has(p.id)).map(row);
    const csv = [HEADER, ...rows].map((cells) => `${cells.join(";")}\r\n`).join("");
    const list = new Uint8Array(zipped("ZV_BALIKOVNY.csv", encoded(csv)));
    return c.body(list, 200, { "content-type": "application/zip" });
  });
  app.post("/balikovna-points/_state", async (c) => {
    const body: unknown = await c.req.json().catch(() => null);
    const state = typeof body === "object" && body !== null ? body : {};
    down = "down" in state && state.down === true;
    holdMs = "holdMs" in state ? Math.min(Math.max(Number(state.holdMs) || 0, 0), 60_000) : 0;
    closed.clear();
    if ("closed" in state && Array.isArray(state.closed))
      for (const id of state.closed) closed.add(String(id));
    return c.json({ down, holdMs, closed: [...closed] });
  });
}
