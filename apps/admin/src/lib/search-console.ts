import type { Tone } from "@platform/ui";
import { api, queryClient, type Schemas, tenantHeader, unwrap } from "./api.ts";
import { isSameShop, tenantKey } from "./me.ts";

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

export function wordNotOnPage(warning: string): { field: string; word: string } | undefined {
  const [, field, word] = /^not_on_page:([a-z_]+):(.+)$/.exec(warning) ?? [];
  return field && word ? { field, word } : undefined;
}

export function tickedAtFirst(p: Pick<Schemas["Proposal"], "changes" | "warnings">) {
  const doubtful = p.warnings.map((w) => wordNotOnPage(w)?.field);
  return p.changes.filter((c) => !doubtful.includes(c.field));
}

export async function checkProperty(property: string): Promise<boolean> {
  const key = tenantKey("search-console");
  try {
    const state = await unwrap(
      api.PUT("/admin/v1/search-console", {
        params: { header: tenantHeader() },
        body: { property },
      }),
    );
    if (!isSameShop(key)) return false;
    queryClient.setQueryData(key, state);
    return true;
  } catch (err) {
    if (!isSameShop(key)) return false;
    throw err;
  }
}
