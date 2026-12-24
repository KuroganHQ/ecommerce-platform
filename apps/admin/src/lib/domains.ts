import type { Schemas } from "./api.ts";

type Domain = Schemas["ShopDomain"];

const OVERDUE_MS = 2 * 60_000;
const POLL_MS = 10_000;
const POLL_OVERDUE_MS = 60_000;

export function hostnameOf(typed: string): string {
  const text = typed.trim();
  try {
    return new URL(/^https?:\/\//i.test(text) ? text : `https://${text}`).hostname;
  } catch {
    return text;
  }
}

export const needsSetup = (d: Domain) => !d.is_platform && !d.unavailable && d.state !== "working";

export const mainOf = (d: Domain, all: readonly Domain[]) =>
  all.find((o) => o.market_id === d.market_id && o.is_main);

export function leadsTo(d: Domain, all: readonly Domain[]): string | undefined {
  const main = mainOf(d, all);
  return main && main !== d && !main.is_platform && main.state === "working" && opens(d)
    ? main.hostname
    : undefined;
}

export const proven = (d: Domain) =>
  d.is_platform || d.records.some((r) => r.purpose === "ownership" && r.status === "ok");
const opens = (d: Domain) => !d.unavailable && proven(d);

export function explain(d: Domain, all: readonly Domain[]) {
  if (d.unavailable) return "isUnavailable";
  if (needsSetup(d)) {
    if (d.is_main) return "mainBroken";
    return d.state === "waiting_certificate" ? "certificateComing" : "setRecords";
  }
  if (d.is_main) {
    return all.some((o) => leadsTo(o, all) === d.hostname) ? "isMainWithOthers" : "isMain";
  }
  if (leadsTo(d, all)) return "leadsToMain";
  return mainOf(d, all) ? "opensToo" : "opens";
}

export function checkProgress(d: Domain, now: number) {
  const next = d.next_check_at ? Date.parse(d.next_check_at) : undefined;
  if (next !== undefined && next <= now)
    return now - next > OVERDUE_MS ? "checkOverdue" : "checkingNow";
  if (next !== undefined) return "checkedNext";
  return d.state === "working" ? "checkedWorking" : "checksEnded";
}

export function pollEvery(all: readonly Domain[], now: number): number | false {
  const checks = all.filter((d) => !d.unavailable).map((d) => checkProgress(d, now));
  if (checks.some((c) => c === "checkingNow" || c === "checkedNext")) return POLL_MS;
  return checks.includes("checkOverdue") ? POLL_OVERDUE_MS : false;
}

export function unconnectedBareName(d: Domain, all: readonly Domain[]): string | undefined {
  const bare = d.hostname.startsWith("www.") ? d.hostname.slice(4) : undefined;
  return bare && !all.some((o) => o.hostname === bare) ? bare : undefined;
}
