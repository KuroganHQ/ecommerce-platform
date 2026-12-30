/**
 * The theme builder's check report (`RevisionDetail.checks`, WP23) as the admin shows it.
 * The API passes it through as JSON, so it is narrowed here instead of trusted.
 */
import type { Tone } from "@platform/ui";
import type { Schemas } from "./api.ts";

export interface StepView {
  name: string;
  status: "passed" | "failed" | "skipped";
  ms: number | null;
  log: string;
}

export interface PageBudget {
  path: string;
  kind: string;
  lcpMs: number | null;
  missedLcpTargetMs: number | null;
  tbtMs: number | null;
  cls: number | null;
  jsKb: number | null;
  jsRumKb: number | null;
  calls: number | null;
  axe: string[];
  failures: string[];
}

export interface ReportView {
  pipeline: string;
  steps: StepView[];
  pages: PageBudget[];
  failures: string[];
}

const obj = (v: unknown): Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) ? v : null);
const str = (v: unknown): string => (typeof v === "string" ? v : "");
const kb = (v: unknown) => {
  const n = num(v);
  return n === null ? null : Math.round((n / 1024) * 10) / 10;
};

export function parseReport(checks: unknown): ReportView {
  const c = obj(checks);
  const steps = arr(c.steps).map((s): StepView => {
    const o = obj(s);
    const status = o.status === "passed" || o.status === "failed" ? o.status : "skipped";
    return { name: str(o.name), status, ms: num(o.ms), log: str(o.log) };
  });
  const budget = arr(c.steps)
    .map(obj)
    .find((s) => s.name === "budget");
  const pages = arr(budget?.pages).map((p): PageBudget => {
    const o = obj(p);
    return {
      path: str(o.path),
      kind: str(o.kind),
      lcpMs: num(o.lcp_ms),
      missedLcpTargetMs: num(o.missed_lcp_target_ms),
      tbtMs: num(o.tbt_ms),
      cls: num(o.cls),
      jsKb: kb(o.js_gzip),
      jsRumKb: kb(o.js_gzip_with_rum),
      calls: num(o.calls),
      axe: arr(o.axe).map((a) => str(obj(a).id)),
      failures: arr(o.failures).map(str),
    };
  });
  return {
    pipeline: str(c.pipeline),
    steps,
    pages,
    failures: arr(c.failures).map(str).filter(Boolean),
  };
}

export const componentsPage = (path: string) => /^\/#components-(\d+)$/.exec(path)?.[1];

export const slowPages = (report: ReportView) =>
  report.pages.flatMap(({ kind, lcpMs, missedLcpTargetMs }) =>
    lcpMs !== null && missedLcpTargetMs !== null
      ? [{ kind, seconds: Math.ceil(lcpMs / 10) / 100, target: missedLcpTargetMs / 1000 }]
      : [],
  );

const PREVIEW_PAGES = ["home", "category", "product"] as const;

export const previewPages = (report: ReportView) =>
  PREVIEW_PAGES.flatMap((kind) => {
    const page = report.pages.find((p) => p.kind === kind);
    return page ? [{ kind, path: page.path }] : [];
  });

export function atPath(address: string, path: string): string {
  const url = new URL(address);
  url.pathname = path;
  return url.href;
}

const PAGE_PATH = /^\/(?!\/)[\w\-./%]{0,500}$/;
export const isPagePath = (path: unknown): path is string =>
  typeof path === "string" && PAGE_PATH.test(path);

/** Statuses that are still moving (the list polls while one exists). */
export const PENDING = new Set(["draft", "building", "checking"]);

export function statusTone(status: string): Tone {
  if (status === "published") return "success";
  if (status === "ready") return "turn";
  if (status === "failed") return "error";
  if (PENDING.has(status)) return "info";
  return "neutral";
}

type Revision = Schemas["RevisionSummary"];

export type AiRun = { revision_id?: string | null; status: string };

const DAY_MS = 86_400_000;

export function aiReview(version: Revision, runs: readonly AiRun[]): string | undefined {
  if (version.change !== "ai" || version.status !== "ready") return undefined;
  const status = runs.find((r) => r.revision_id === version.id)?.status ?? "unknown";
  return status === "accepted" ? undefined : status;
}

export const codeOpens = (version: Revision, runs: readonly AiRun[]): boolean =>
  version.change !== "ai" ||
  Boolean(version.published_at) ||
  runs.some((r) => r.revision_id === version.id && r.status === "accepted");

export function waitingVersion(
  items: readonly Revision[],
  runs: readonly AiRun[],
  now = new Date(),
): Revision | undefined {
  const published = Math.max(0, ...items.filter((r) => r.published_at).map((r) => r.number));
  const accepted = (r: Revision) =>
    r.change !== "ai" || runs.some((run) => run.revision_id === r.id && run.status === "accepted");
  const recent = (r: Revision) => now.getTime() - Date.parse(r.status_changed_at) < DAY_MS;
  return [...items]
    .sort((a, b) => b.number - a.number)
    .find(
      (r) =>
        r.number > published &&
        accepted(r) &&
        (PENDING.has(r.status) || r.status === "ready" || (r.status === "failed" && recent(r))),
    );
}

export const previousVersion = (items: readonly Revision[]): Revision | undefined =>
  items
    .filter((r) => r.status === "superseded")
    .sort((a, b) => Date.parse(b.status_changed_at) - Date.parse(a.status_changed_at))[0];

const MADE_FROM_LIVE = ["preset", "components"];
export const outdated = (
  version: Revision | undefined,
  live: Revision | undefined,
  refused?: string,
): boolean =>
  version?.status === "ready" &&
  MADE_FROM_LIVE.includes(version.change) &&
  (version.parent_id !== live?.id || version.id === refused);

export function shopOfPreview(url: string): string {
  const { protocol, host } = new URL(url);
  return `${protocol}//${host.replace(/^preview-\d+--/, "")}`;
}

export const COLOR_SECTIONS = {
  main: ["identity", "buy", "buy-hover", "background", "foreground"],
  details: [
    "identity-ink",
    "muted-foreground",
    "subtle",
    "card",
    "muted",
    "identity-wash",
    "border",
    "input",
  ],
  signals: [
    "sale",
    "sale-wash",
    "stock-in",
    "stock-low",
    "rating",
    "review-wash",
    "guarantee-wash",
  ],
  footer: ["panel", "panel-foreground", "panel-ink", "panel-raised", "panel-deep"],
} as const;

export type ColorKey = (typeof COLOR_SECTIONS)[keyof typeof COLOR_SECTIONS][number];
export type ColorSection = keyof typeof COLOR_SECTIONS | "other";

export const isColorKey = (key: string): key is ColorKey =>
  Object.values(COLOR_SECTIONS).some((keys) => keys.some((k) => k === key));

export function colorSections(
  colors: Record<string, string>,
): { section: ColorSection; keys: string[] }[] {
  const sections: { section: ColorSection; keys: string[] }[] = [
    ...(["main", "details", "signals", "footer"] as const).map((section) => ({
      section,
      keys: COLOR_SECTIONS[section].filter((k) => k in colors),
    })),
    { section: "other", keys: Object.keys(colors).filter((k) => !isColorKey(k)) },
  ];
  return sections.filter((s) => s.keys.length > 0);
}

/** Design tokens as edited in the admin (the same allowlist as `theme.tokens.json`, A6). */
export type TokenGroups = {
  colors: Record<string, string>;
  fonts: Record<string, string>;
  radius: Record<string, string>;
};

const COLOR = /^(#[0-9a-fA-F]{6}|oklch\(\s*[0-9.]+%?\s+[0-9.]+\s+[0-9.]+\s*\))$/;
const FONT = /^[A-Za-z0-9 ,'"-]{1,120}$/;
const LENGTH = /^(0|[0-9]{1,3}(\.[0-9]{1,3})?(rem|px))$/;

export function tokenGroups(v: unknown): TokenGroups {
  const o = obj(v);
  const group = (g: unknown) =>
    Object.fromEntries(
      Object.entries(obj(g)).filter((e): e is [string, string] => typeof e[1] === "string"),
    );
  return { colors: group(o.colors), fonts: group(o.fonts), radius: group(o.radius) };
}

/** Field-level problems (key → message key) before anything is sent. */
export function tokenErrors(t: TokenGroups): Record<string, "color" | "font" | "length"> {
  const out: Record<string, "color" | "font" | "length"> = {};
  for (const [k, v] of Object.entries(t.colors))
    if (!COLOR.test(v.trim())) out[`colors.${k}`] = "color";
  for (const [k, v] of Object.entries(t.fonts))
    if (!FONT.test(v.trim())) out[`fonts.${k}`] = "font";
  for (const [k, v] of Object.entries(t.radius))
    if (!LENGTH.test(v.trim())) out[`radius.${k}`] = "length";
  return out;
}

export const fontName = (stack: string) => (stack.split(",")[0] ?? "").replace(/["']/g, "").trim();

/** `#rrggbb` for the native colour picker, when the value is one. */
export const hexOf = (v: string) => (/^#[0-9a-fA-F]{6}$/.test(v.trim()) ? v.trim() : undefined);

/** AI theme edits (WP24): a run that is still working (poll it). */
export const RUN_ACTIVE = new Set(["queued", "running"]);

export function runTone(status: string): Tone {
  if (status === "accepted") return "success";
  if (status === "succeeded") return "turn";
  if (status === "failed") return "error";
  if (RUN_ACTIVE.has(status)) return "info";
  return "neutral";
}

type Chained = Pick<Schemas["AiThemeRunSummary"], "id" | "chain_id" | "continues_run_id">;

export function chainSteps<R extends Chained>(
  runs: readonly R[],
  chain: string | undefined,
): { run: R; number: number; branchedFrom: number | undefined }[] {
  const steps = runs.filter((r) => r.chain_id === chain).reverse();
  return steps.map((run, i) => {
    const from = steps.findIndex((s) => s.id === run.continues_run_id);
    return { run, number: i + 1, branchedFrom: from < 0 || from === i - 1 ? undefined : from + 1 };
  });
}

export const otherDesigns = <R extends Chained>(
  runs: readonly R[],
  chain: string | undefined,
): R[] =>
  runs.filter(
    (r, i) => r.chain_id !== chain && runs.findIndex((o) => o.chain_id === r.chain_id) === i,
  );

const CHANGES = new Set(["write_file", "replace_in_file", "delete_file", "quick_check"]);
const CHECKS = new Set(["run_checks", "full_check"]);

export type RunPhase = "waiting" | "reading" | "changing" | "building" | "checking";

export function runPhase(
  run: AiRun,
  steps: readonly Pick<Schemas["AiThemeStep"], "tool" | "ok" | "at">[],
  versions: readonly Revision[],
): RunPhase {
  if (run.status === "queued") return "waiting";
  const last = steps.at(-1);
  if (run.revision_id) {
    const version = versions.find((v) => v.id === run.revision_id);
    const reported = version && last && Date.parse(last.at) > Date.parse(version.status_changed_at);
    if (!reported) return version?.artifact_id ? "checking" : "building";
  }
  if (last && CHECKS.has(last.tool)) return last.ok ? "checking" : "changing";
  return CHANGES.has(last?.tool ?? "") ? "changing" : "reading";
}

export function builtVersions(
  run: Pick<Schemas["AiThemeRunSummary"], "created_at" | "revision_number">,
  versions: readonly Revision[],
): Revision[] {
  const last = run.revision_number ?? 0;
  return versions
    .filter(
      (v) =>
        v.change === "ai" &&
        v.artifact_id &&
        v.number <= last &&
        Date.parse(v.created_at) >= Date.parse(run.created_at),
    )
    .sort((a, b) => b.number - a.number);
}

type Step = ReturnType<
  typeof chainSteps<Chained & Pick<Schemas["AiThemeRunSummary"], "created_at" | "revision_number">>
>[number];

export function startedFrom(
  run: Pick<Chained, "continues_run_id"> | undefined,
  steps: readonly Step[],
  versions: readonly Revision[],
): { version: Revision; number: number } | undefined {
  const before = steps.find((s) => s.run.id === run?.continues_run_id);
  if (!before) return undefined;
  const [version] = builtVersions(before.run, versions);
  return version ? { version, number: before.number } : startedFrom(before.run, steps, versions);
}

export function previewMark(
  versionStatus: string,
  runStatus: string,
): "running" | "passed" | "failed" {
  if (!PENDING.has(versionStatus) && versionStatus !== "failed") return "passed";
  return RUN_ACTIVE.has(runStatus) ? "running" : "failed";
}

interface OtherVersion {
  version: Revision;
  mark: "running" | "passed" | "failed";
  next: "checks" | "preview";
}

export function newestOther(
  items: readonly Revision[],
  runs: readonly AiRun[],
  now = new Date(),
): OtherVersion | undefined {
  const [version] = items.filter((r) => !r.active).sort((a, b) => b.number - a.number);
  if (!version || version.id === waitingVersion(items, runs, now)?.id) return undefined;
  const run = runs.find((r) => r.revision_id === version.id);
  return {
    version,
    mark: PENDING.has(version.status) ? "running" : previewMark(version.status, run?.status ?? ""),
    next: version.status !== "failed" && version.artifact_id ? "preview" : "checks",
  };
}

export type DiffKind = "file" | "hunk" | "add" | "del" | "ctx";

/** A unified diff split into lines tagged for colouring (no HTML is ever built from it). */
export function diffLines(diff: string): { kind: DiffKind; text: string }[] {
  return diff
    .split("\n")
    .filter((line, i, all) => line !== "" || i < all.length - 1)
    .map((text) => {
      const kind: DiffKind =
        text.startsWith("+++ ") || text.startsWith("--- ") || text.startsWith("Binary file ")
          ? "file"
          : text.startsWith("@@")
            ? "hunk"
            : text.startsWith("+")
              ? "add"
              : text.startsWith("-")
                ? "del"
                : "ctx";
      return { kind, text };
    });
}
