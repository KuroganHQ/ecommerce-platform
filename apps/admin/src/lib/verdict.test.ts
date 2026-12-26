import * as i18n from "@solid-primitives/i18n";
import { describe, expect, it } from "vitest";
import { cs } from "../i18n/cs.ts";
import { en } from "../i18n/en.ts";
import { sk } from "../i18n/sk.ts";
import type { Schemas } from "./api.ts";
import type { Message } from "./experiments.ts";
import { resultOf, runningTime, verdictOf } from "./verdict.ts";

type Detail = Schemas["ExperimentDetail"];
const dictionaries = { cs, sk, en };
type Locale = keyof typeof dictionaries;

const say = ({ key, params }: Message, locale: Locale) =>
  i18n
    .translator(() => i18n.flatten(dictionaries[locale]), i18n.resolveTemplate)(key, params)
    .replaceAll("\u00a0", " ");
const said = (d: Detail, locale: Locale) => {
  const { title, body } = verdictOf(d, locale);
  return `${say(title, locale)}. ${say(body, locale)}`;
};

const experiment: Schemas["Experiment"] = {
  id: "0190a0b0-0000-7000-8000-000000000001",
  name: "home",
  version: 1,
  status: "running",
  change: { kind: "hero", hero: { title: { cs: "Jaro je tady" } } },
  created_at: "2026-09-30T12:00:00Z",
  started_at: "2026-10-01T12:00:00Z",
  stopped_at: null,
  stop_reason: null,
  promoted_at: null,
};
const arm = (converters: number, p_best: number): Schemas["ArmReadout"] => ({
  assigned: 6000,
  subjects: 5000,
  converters,
  conversion_rate: converters / 5000,
  p_best,
  expected_loss: 0.0004,
});
type State = Schemas["ReadoutState"];
const detail = (
  state: State,
  e: Partial<Schemas["Experiment"]> = {},
  r: Partial<Schemas["Readout"]> = {},
): Detail => ({
  experiment: { ...experiment, ...e },
  readout: {
    as_of: "2026-10-22T00:00:00Z",
    decides_from: "2026-10-23T00:00:00Z",
    final: false,
    min_converters: 100,
    control: arm(87, 0.01),
    variant: arm(112, 0.99),
    ...r,
    state,
  },
});

const TIME: State = { state: "collecting", need: "time" };
const BUYERS: State = { state: "collecting", need: "converters" };
const EVIDENCE: State = { state: "collecting", need: "evidence" };
const B_WINS: State = { state: "winner", arm: "variant" };
const A_WINS: State = { state: "winner", arm: "control" };
const SAME: State = { state: "no_difference", basis: "equivalent" };
const ENDED: State = { state: "no_difference", basis: "ended" };
const STATES = [TIME, BUYERS, EVIDENCE, B_WINS, A_WINS, SAME, ENDED];

const stopped = (
  stop_reason: Schemas["StopReason"],
  more: Partial<Schemas["Experiment"]> = {},
) => ({
  status: "stopped" as const,
  stop_reason,
  stopped_at: "2026-10-21T12:00:00Z",
  ...more,
});
const component = { change: { kind: "component" as const } };

const table: [string, Detail, string, string, string, string | undefined][] = [
  [
    "a prepared test",
    { experiment: { ...experiment, status: "draft", started_at: null }, readout: null },
    "draft",
    "neutral",
    "start",
    undefined,
  ],
  ["fewer than two weeks", detail(TIME), "tooEarly", "info", "wait", undefined],
  ["too few buyers", detail(BUYERS), "fewBuyers", "info", "wait", undefined],
  ["nothing clear yet", detail(EVIDENCE), "unclear", "info", "wait", undefined],
  ["B wins", detail(B_WINS), "betterB", "success", "useB", "variant"],
  [
    "B wins and lives in the theme code",
    detail(B_WINS, component),
    "betterInTheme",
    "success",
    "theme",
    "variant",
  ],
  ["A wins", detail(A_WINS), "worseB", "turn", "keepA", "control"],
  ["no difference", detail(SAME), "same", "turn", "keepA", undefined],
  [
    "stopped, last purchases still counted",
    detail(BUYERS, stopped("manual")),
    "counting",
    "info",
    "wait",
    undefined,
  ],
  [
    "stopped before two weeks",
    detail(TIME, stopped("manual"), { decides_from: null }),
    "notEnough",
    "neutral",
    "again",
    undefined,
  ],
  [
    "ended without enough buyers",
    detail(BUYERS, stopped("max_duration"), { final: true }),
    "notEnough",
    "neutral",
    "again",
    undefined,
  ],
  [
    "ended, B wins",
    detail(B_WINS, stopped("max_duration"), { final: true }),
    "betterB",
    "success",
    "useB",
    "variant",
  ],
  ["ended, A wins", detail(A_WINS, stopped("manual")), "keptA", "neutral", "again", "control"],
  [
    "ended without a clear difference",
    detail(ENDED, stopped("max_duration"), { final: true }),
    "noDifference",
    "neutral",
    "again",
    undefined,
  ],
  ["ended, equal", detail(SAME, stopped("manual")), "noDifference", "neutral", "again", undefined],
  [
    "stopped by the guardrail",
    detail(EVIDENCE, stopped("harm")),
    "harm",
    "warning",
    "again",
    undefined,
  ],
  [
    "stopped by the guardrail, then A wins",
    detail(A_WINS, stopped("harm"), { final: true }),
    "keptA",
    "neutral",
    "again",
    "control",
  ],
  ["uneven split", detail(EVIDENCE, stopped("srm")), "uneven", "error", "again", undefined],
  [
    "B is used by everyone",
    detail(B_WINS, stopped("promoted", { promoted_at: "2026-10-21T12:00:00Z" })),
    "used",
    "success",
    "again",
    undefined,
  ],
];

describe("the verdict of a test", () => {
  it.each(table)("%s", (_, d, key, tone, next, better) => {
    const v = verdictOf(d, "en");
    expect([v.key, v.tone, v.next, v.better]).toEqual([key, tone, next, better]);
  });

  it("covers every state, stop reason and language with a whole sentence", () => {
    const reasons = ["manual", "promoted", "srm", "harm", "max_duration"] as const;
    const all = [
      ...table.map(([, d]) => d),
      ...STATES.flatMap((s) =>
        [detail(s), ...reasons.map((r) => detail(s, stopped(r)))].flatMap((d) => [
          d,
          { ...d, readout: null },
        ]),
      ),
    ];
    for (const d of all)
      for (const locale of ["en", "cs", "sk"] as const) {
        const text = said(d, locale);
        expect(text).toMatch(/^\S.+\. \S.+[.]$/);
        expect(text).not.toMatch(/\{\{|undefined|variant|control|conver|signific|konverz/i);
      }
  });

  it("names a better version only after the server did", () => {
    for (const s of STATES)
      for (const e of [{}, stopped("manual"), stopped("max_duration"), stopped("srm")])
        for (const final of [false, true]) {
          const { better } = verdictOf(detail(s, e, { final }), "en");
          if (better) expect(s).toEqual({ state: "winner", arm: better });
        }
  });

  it("says how much is missing", () => {
    expect(said(detail(TIME), "sk")).toBe(
      "Na výsledok je ešte priskoro. Prvý výsledok môže byť 23. 10. 2026. Dovtedy nechajte test bežať, nemusíte nič robiť.",
    );
    expect(said(detail(BUYERS), "en")).toBe(
      "Too few people have bought so far. Each version needs at least 100 buyers: A has 87, B has 112. Let the test run, there is nothing to do.",
    );
  });

  it("calls a stop by the guardrail a precaution until the readout names A", () => {
    for (const state of STATES.filter((s) => s !== A_WINS)) {
      const { key, better } = verdictOf(detail(state, stopped("harm")), "en");
      expect([key, better]).toEqual(["harm", undefined]);
    }
    expect(said(detail(EVIDENCE, stopped("harm")), "en")).toBe(
      "Version B looked like it was selling worse, so we stopped the test to be safe. This is not a certain result. The shop kept version A, there is nothing to do.",
    );
    expect(said(detail(EVIDENCE, stopped("harm")), "sk")).toBe(
      "Zdalo sa, že verzia B predáva horšie, preto sme test pre istotu zastavili. Nie je to istý výsledok. V obchode zostala verzia A, nemusíte nič robiť.",
    );
    expect(said(detail(A_WINS, stopped("harm")), "en")).toContain("Version B sold worse.");
  });

  it("speaks of a finished test in the past and not of the shop of today", () => {
    const used = stopped("promoted", { promoted_at: "2026-12-06T12:00:00Z" });
    expect(said(detail(B_WINS, used), "sk")).toBe(
      "Verziu B ste 6. 12. 2026 dali do obchodu. Odvtedy sa obchod mohol zmeniť.",
    );
    expect(said(detail(B_WINS, stopped("max_duration")), "en")).toMatch(/^Version B sold better\./);
    for (const s of STATES)
      for (const reason of ["manual", "srm", "harm", "max_duration"] as const)
        expect(said(detail(s, stopped(reason)), "en")).not.toMatch(/everyone sees|sells/i);
  });

  it("says when the last purchases are counted, on the first midnight after seven days", () => {
    expect(said(detail(BUYERS, stopped("manual")), "en")).toContain("Oct 29, 2026");
    const midnight = { stopped_at: "2026-10-21T00:00:00Z" };
    expect(said(detail(BUYERS, stopped("manual", midnight)), "en")).toContain("Oct 28, 2026");
  });

  it("still tells what the test showed once B is used", () => {
    const used = (state: State) =>
      say(
        resultOf(
          detail(state, stopped("promoted", { promoted_at: "2026-10-21T12:00:00Z" }), {
            final: true,
          }),
          "en",
        ).title,
        "en",
      );
    expect([B_WINS, A_WINS, ENDED, TIME].map(used)).toEqual([
      "Version B sold better",
      "Version B sold worse",
      "There was no clear difference",
      "The test ended before it could show anything",
    ]);
  });

  it("does not claim a result for a started test without numbers", () => {
    expect(verdictOf({ ...detail(TIME), readout: null }, "en").key).toBe("unclear");
    expect(verdictOf({ ...detail(TIME, stopped("manual")), readout: null }, "en").key).toBe(
      "notEnough",
    );
  });
});

describe("how long a test runs", () => {
  const now = new Date("2026-10-13T18:00:00Z");
  it("counts whole days in the words of the language", () => {
    expect(runningTime(experiment, "sk", now)).toBe("12 dní");
    expect(runningTime({ ...experiment, started_at: "2026-10-11T12:00:00Z" }, "sk", now)).toBe(
      "2 dni",
    );
    expect(runningTime(experiment, "en", now)).toBe("12 days");
  });
  it("stops with the test and is empty before it", () => {
    expect(runningTime({ ...experiment, ...stopped("manual") }, "cs", now)).toBe("20 dnů");
    expect(runningTime({ ...experiment, started_at: null }, "cs", now)).toBeUndefined();
  });
});
