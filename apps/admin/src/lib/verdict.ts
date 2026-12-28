import type { Tone } from "@platform/ui";
import type { en } from "../i18n/en.ts";
import { formatNumber } from "./analytics.ts";
import type { Schemas } from "./api.ts";
import type { Message } from "./experiments.ts";

type Detail = Schemas["ExperimentDetail"];
type Experiment = Schemas["Experiment"];
export type VerdictKey = keyof (typeof en)["experiments"]["verdict"] & string;
export type Next = "start" | "wait" | "useB" | "keepA" | "theme" | "again";
interface Rule {
  tone: Tone;
  next: Next;
  better?: Schemas["Side"];
}

export const VERDICTS: Record<VerdictKey, Rule> = {
  draft: { tone: "neutral", next: "start" },
  tooEarly: { tone: "info", next: "wait" },
  fewBuyers: { tone: "info", next: "wait" },
  unclear: { tone: "info", next: "wait" },
  betterB: { tone: "success", next: "useB", better: "variant" },
  betterInTheme: { tone: "success", next: "theme", better: "variant" },
  worseB: { tone: "turn", next: "keepA", better: "control" },
  same: { tone: "turn", next: "keepA" },
  counting: { tone: "info", next: "wait" },
  notEnough: { tone: "neutral", next: "again" },
  wonB: { tone: "success", next: "again", better: "variant" },
  keptA: { tone: "neutral", next: "again", better: "control" },
  noDifference: { tone: "neutral", next: "again" },
  harm: { tone: "warning", next: "again" },
  uneven: { tone: "error", next: "again" },
  used: { tone: "success", next: "again" },
};

const WAITS_FOR = {
  time: "tooEarly",
  converters: "fewBuyers",
  evidence: "unclear",
} as const satisfies Record<Schemas["Need"], VerdictKey>;

function keyOf({ experiment: e, readout: r }: Detail): VerdictKey {
  if (e.status === "draft") return "draft";
  if (e.promoted_at) return "used";
  if (e.stop_reason === "srm") return "uneven";
  const aWon = r?.state.state === "winner" && r.state.arm === "control";
  if (e.stop_reason === "harm" && !aWon) return "harm";
  const running = e.status === "running";
  if (!r) return running ? "unclear" : "notEnough";
  switch (r.state.state) {
    case "collecting":
      if (running) return WAITS_FOR[r.state.need];
      return r.final || !r.decides_from ? "notEnough" : "counting";
    case "winner":
      if (r.state.arm === "control") return running ? "worseB" : "keptA";
      return e.change.kind === "component" ? "betterInTheme" : "betterB";
    case "no_difference":
      return running ? "same" : "noDifference";
  }
}

const DAY_MS = 86_400_000;
const WINDOW_DAYS = 7;

const finalDay = (stoppedAt: string) =>
  new Date((Math.ceil(Date.parse(stoppedAt) / DAY_MS) + WINDOW_DAYS) * DAY_MS).toISOString();

export const verdictOf = (detail: Detail, locale: string) => say(detail, keyOf(detail), locale);

export function resultOf(detail: Detail, locale: string) {
  const { experiment } = detail;
  if (!experiment.promoted_at) return verdictOf(detail, locale);
  const key = keyOf({ ...detail, experiment: { ...experiment, promoted_at: null } });
  return say(detail, key === "betterB" ? "wonB" : key, locale);
}

function say({ experiment: e, readout: r }: Detail, key: VerdictKey, locale: string) {
  const day = (iso: string | null | undefined, timeZone?: string) =>
    iso
      ? new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeZone }).format(new Date(iso))
      : "";
  const dates: Partial<Record<VerdictKey, string>> = {
    tooEarly: day(r?.decides_from, "UTC"),
    counting: day(e.stopped_at && finalDay(e.stopped_at), "UTC"),
    used: day(e.promoted_at),
  };
  const count = (n: number | undefined) => formatNumber(n ?? 0, locale);
  const params = {
    date: dates[key] ?? "",
    min: count(r?.min_converters),
    a: count(r?.control.converters),
    b: count(r?.variant.converters),
  };
  const ended = e.status === "stopped" && VERDICTS[key].better === "variant";
  const title: Message = { key: `experiments.verdict.${ended ? "wonB" : key}.title`, params };
  const body: Message = { key: `experiments.verdict.${key}.body`, params };
  return { key, ...VERDICTS[key], title, body };
}

export type Verdict = ReturnType<typeof verdictOf>;

export function runningTime(e: Experiment, locale: string, now = new Date()): string | undefined {
  if (!e.started_at) return undefined;
  const end = e.stopped_at ? Date.parse(e.stopped_at) : now.getTime();
  const days = Math.floor((end - Date.parse(e.started_at)) / DAY_MS);
  return new Intl.NumberFormat(locale, {
    style: "unit",
    unit: "day",
    unitDisplay: "long",
  }).format(Math.max(0, days));
}
