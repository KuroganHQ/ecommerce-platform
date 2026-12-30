import type { Tone } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { api, type Schemas, tenantHeader, unwrap } from "./api.ts";
import { tenantKey } from "./me.ts";
import { PENDING } from "./themes.ts";

type Connection = Schemas["ThemeGithubConnection"];
export type ConnectionState = "connected" | "reading" | "later" | "broken";

export const STATE_TONES: Record<ConnectionState, Tone> = {
  connected: "success",
  reading: "info",
  later: "info",
  broken: "error",
};

const SOON_MS = 2_000;
const CALM_MS = 10_000;

export function stateOf(c: Pick<Connection, "problem" | "syncing">): ConnectionState {
  if (c.syncing) return "reading";
  if (!c.problem) return "connected";
  return ["waiting", "busy", "unreachable"].includes(c.problem) ? "later" : "broken";
}

/** A push can arrive at any time, so an open page looks again; often while something goes on. */
export function pollEvery(c: Connection | null | undefined): number | false {
  if (!c) return false;
  const busy = c.syncing || c.problem === "waiting" || PENDING.has(c.version?.status ?? "");
  return busy ? SOON_MS : CALM_MS;
}

export function useThemeGithub(on: () => boolean) {
  return createQuery(() => ({
    queryKey: tenantKey("theme-github"),
    enabled: on(),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/themes/github", { params: { header: tenantHeader() } })),
    refetchInterval: (q: { state: { data?: Schemas["ThemeGithubState"] } }) =>
      pollEvery(q.state.data?.connection),
  }));
}
