import type { Tone } from "@platform/ui";
import type { Schemas } from "./api.ts";

type Connection = Schemas["SearchConsoleConnection"];
type Page = Schemas["SearchConsolePage"];

export type ConnectionState = "working" | "waiting" | "delayed" | "broken";

export const STATE_TONES: Record<ConnectionState, Tone> = {
  working: "success",
  waiting: "info",
  delayed: "warning",
  broken: "error",
};

export function stateOf(c: Pick<Connection, "problem" | "last_read_at">): ConnectionState {
  if (c.problem === "busy" || c.problem === "unreachable") return "delayed";
  if (c.problem) return "broken";
  return c.last_read_at ? "working" : "waiting";
}

export function recordHref(page: Pick<Page, "address" | "record">): string | undefined {
  const record = page.record;
  switch (record?.entity_type) {
    case "product":
      return `/products/${record.id}`;
    case "category":
      return "/categories";
    case "page": {
      const blog = new URL(page.address).pathname.split("/").includes("blog");
      return `${blog ? "/content/blog" : "/content/pages"}/${record.id}`;
    }
    default:
      return undefined;
  }
}

export function readable(address: string): string {
  const bare = address.replace(/^https?:\/\//, "");
  try {
    return decodeURI(bare);
  } catch {
    return bare;
  }
}

export const NOT_ON_PAGE = "not_on_page:";
