import type { Tone } from "@platform/ui";
import type { en } from "../i18n/en.ts";
import { formatNumber, formatPercent } from "./analytics.ts";
import type { Schemas } from "./api.ts";
import { type AiRun, aiReview, RUN_ACTIVE } from "./themes.ts";

type Copy = (typeof en)["experiments"];
type StateKey = keyof Copy["state"] & string;
type StopKey = `experiments.stopReason.${keyof Copy["stopReason"] & string}`;

export interface Message {
  key:
    | `experiments.state.${StateKey}`
    | StopKey
    | `experiments.change.${keyof Copy["change"] & string}`
    | `experiments.estimate.${"none" | "fits" | "tooLong"}`
    | "experiments.form.heroMissing";
  params: Record<string, string>;
}

export const STATUS_TONE: Record<Schemas["ExperimentStatus"], Tone> = {
  draft: "neutral",
  running: "info",
  stopped: "neutral",
};

type Readout = Schemas["Readout"];
type Pending = Readout & { decides_from: string };

const state = (key: StateKey, params: Record<string, string> = {}): Message => ({
  key: `experiments.state.${key}`,
  params,
});

const snapshotDay = (iso: string, locale: string) =>
  new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeZone: "UTC" }).format(new Date(iso));

const localDay = (iso: string, locale: string) =>
  new Intl.DateTimeFormat(locale, { dateStyle: "medium" }).format(new Date(iso));

export const flooredChance = (p: number, locale: string) =>
  formatPercent(Math.floor(p * 1000) / 1000, locale);

export const perThousand = (rate: number, locale: string) =>
  new Intl.NumberFormat(locale, { maximumFractionDigits: 1 }).format(rate * 1000);

const COLLECTING: Record<Schemas["Need"], (r: Pending, locale: string) => Message> = {
  time: (r, locale) => state("tooEarly", { date: snapshotDay(r.decides_from, locale) }),
  converters: (r, locale) =>
    state("fewBuyers", {
      min: formatNumber(r.min_converters, locale),
      control: formatNumber(r.control.converters, locale),
      variant: formatNumber(r.variant.converters, locale),
    }),
  evidence: () => state("unclear"),
};
const WINNER: Record<Schemas["Side"], StateKey> = {
  control: "winnerControl",
  variant: "winnerVariant",
};
const NO_DIFFERENCE: Record<Schemas["Basis"], StateKey> = {
  equivalent: "same",
  ended: "noWinner",
};

export function readoutMessage(detail: Schemas["ExperimentDetail"], locale: string): Message {
  if (detail.experiment.stop_reason === "srm") return state("untrusted");
  const r = detail.readout;
  if (!r) return state("draft");
  const s = r.state;
  switch (s.state) {
    case "collecting": {
      const { decides_from } = r;
      if (r.final || !decides_from) return state("notEnough");
      return COLLECTING[s.need]({ ...r, decides_from }, locale);
    }
    case "winner":
      return state(WINNER[s.arm], { chance: flooredChance(r[s.arm].p_best, locale) });
    case "no_difference":
      return state(NO_DIFFERENCE[s.basis]);
  }
}

export function estimateMessage(e: Schemas["ExperimentEstimate"], locale: string): Message {
  if (!e.weeks) return { key: "experiments.estimate.none", params: {} };
  return {
    key: e.fits ? "experiments.estimate.fits" : "experiments.estimate.tooLong",
    params: { weeks: formatNumber(e.weeks, locale) },
  };
}

const STOP_KEYS: Record<Schemas["StopReason"], StopKey> = {
  manual: "experiments.stopReason.manual",
  promoted: "experiments.stopReason.promoted",
  srm: "experiments.stopReason.srm",
  harm: "experiments.stopReason.harm",
  max_duration: "experiments.stopReason.max_duration",
};

export function stopMessage(e: Schemas["Experiment"], locale: string): Message | undefined {
  if (!e.stop_reason || !e.stopped_at) return undefined;
  return { key: STOP_KEYS[e.stop_reason], params: { date: localDay(e.stopped_at, locale) } };
}

export function changeMessage(e: Schemas["Experiment"]): Message {
  const c = e.change;
  return c.kind === "theme"
    ? { key: "experiments.change.theme", params: { number: String(c.revision_number) } }
    : { key: `experiments.change.${c.kind}`, params: {} };
}

export const HERO_FIELDS = ["title", "subtitle", "cta"] as const;
type HeroField = (typeof HERO_FIELDS)[number];
export type HeroFields = Record<HeroField, string>;
export type HeroInput =
  | { copy: Schemas["HeroCopy"] | undefined }
  | { missing: Record<string, Partial<Record<HeroField, Message>>> };

const MISSING: Message = { key: "experiments.form.heroMissing", params: {} };

export function heroCopy(fields: Record<string, HeroFields>, locales: string[]): HeroInput {
  const copy: Schemas["HeroCopy"] = {};
  const missing: Record<string, Partial<Record<HeroField, Message>>> = {};
  for (const field of HERO_FIELDS) {
    const texts = locales.map((l) => [l, fields[l]?.[field].trim() ?? ""] as const);
    const filled = texts.filter(([, text]) => text);
    if (filled.length === 0) continue;
    copy[field] = Object.fromEntries(filled);
    for (const [l, text] of texts) if (!text) missing[l] = { ...missing[l], [field]: MISSING };
  }
  if (Object.keys(missing).length > 0) return { missing };
  return { copy: Object.keys(copy).length > 0 ? copy : undefined };
}

const USABLE_STATUSES = ["ready", "published", "superseded"] as const;
type Usable = Schemas["RevisionSummary"] & { status: (typeof USABLE_STATUSES)[number] };
const usable = (r: Schemas["RevisionSummary"]): r is Usable =>
  Boolean(r.artifact_id) && (USABLE_STATUSES as readonly string[]).includes(r.status);

export function testableVersions(
  revisions: readonly Schemas["RevisionSummary"][] | undefined,
  runs: readonly AiRun[] | undefined,
): Usable[] | undefined {
  if (!revisions || !runs) return undefined;
  return revisions.filter(usable).filter((r) => !aiReview(r, runs));
}

type Run = Schemas["AiThemeRunSummary"];
export type TestGoal = Schemas["AiThemeTestGoal"];

export const TEST_GOALS = [
  "add_to_cart",
  "reach_checkout",
  "find_products",
  "other",
] as const satisfies readonly TestGoal[];

const FAILURE_SHOWN_MS = 7 * 86_400_000;
const USABLE_RUNS = new Set(["succeeded", "accepted"]);

const testedVersions = (experiments: readonly Schemas["Experiment"][]) =>
  new Set(
    experiments.flatMap(({ change }) => (change.kind === "theme" ? [change.revision_id] : [])),
  );

export function inPreparation(
  runs: readonly Run[],
  experiments: readonly Schemas["Experiment"][],
  now = new Date(),
): Run[] {
  const tested = testedVersions(experiments);
  const open = (r: Run) =>
    RUN_ACTIVE.has(r.status) ||
    USABLE_RUNS.has(r.status) ||
    (r.status !== "discarded" && now.getTime() - Date.parse(r.updated_at) < FAILURE_SHOWN_MS);
  const settled = new Set<string>();
  return runs.filter((r) => {
    if (!r.test_goal || settled.has(r.chain_id)) return false;
    const used = Boolean(r.revision_id && tested.has(r.revision_id));
    if (used || open(r)) settled.add(r.chain_id);
    return !used && open(r);
  });
}
