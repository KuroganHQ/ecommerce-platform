import type { Schemas } from "./api.ts";

const MAP_PATH = "/v6/";
const MAP_VERSION = "6";

export interface MapAnswer {
  point: Schemas["PickupPoint"] | null;
  unreadable?: true;
}

export function mapUrl(widget: Schemas["PacketaWidget"], country: string, language: string): URL {
  const url = new URL(MAP_PATH, widget.script_url);
  url.hash = `/?${new URLSearchParams({
    apiKey: widget.api_key,
    country: country.toLowerCase(),
    language,
    version: MAP_VERSION,
  })}`;
  return url;
}

function field(of: unknown, name: string): unknown {
  return typeof of === "object" && of !== null ? Reflect.get(of, name) : undefined;
}

function pickupPoint(raw: unknown): Schemas["PickupPoint"] | null {
  const text = (name: string) => {
    const value = field(raw, name);
    return typeof value === "string" || typeof value === "number" ? String(value) : "";
  };
  const point = {
    id: text("id"),
    name: text("name"),
    street: text("street"),
    city: text("city"),
    zip: text("zip"),
    country: text("country").toUpperCase(),
  };
  return Object.values(point).every(Boolean) ? point : null;
}

export function pointMessage(
  event: Pick<MessageEvent, "origin" | "source" | "data">,
  frame: Window | null | undefined,
  map: Pick<URL, "origin">,
): MapAnswer | undefined {
  if (!frame || event.source !== frame || event.origin !== map.origin) return undefined;
  let data: unknown = event.data;
  if (typeof data === "string") {
    try {
      data = JSON.parse(data);
    } catch {
      return undefined;
    }
  }
  if (!field(data, "packetaWidgetMessage")) return undefined;
  const chosen = field(data, "packetaPoint");
  const point = pickupPoint(chosen);
  return chosen && !point ? { point, unreadable: true } : { point };
}
