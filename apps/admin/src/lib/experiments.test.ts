import * as i18n from "@solid-primitives/i18n";
import { describe, expect, it } from "vitest";
import { cs } from "../i18n/cs.ts";
import { en } from "../i18n/en.ts";
import { sk } from "../i18n/sk.ts";
import type { Schemas } from "./api.ts";
import {
  changeMessage,
  estimateMessage,
  flooredChance,
  heroCopy,
  inPreparation,
  type Message,
  perThousand,
  stopMessage,
  testableVersions,
} from "./experiments.ts";

const dictionaries = { cs, sk, en };
type Locale = keyof typeof dictionaries;

function say(m: (locale: Locale) => Message | undefined, locale: Locale): string {
  const t = i18n.translator(() => i18n.flatten(dictionaries[locale]), i18n.resolveTemplate);
  const message = m(locale);
  if (!message) return "";
  const { key, params } = message;
  return t(key, params).replaceAll("\u00a0", " ");
}

const sentences = (m: (locale: Locale) => Message | undefined) => ({
  en: say(m, "en"),
  cs: say(m, "cs"),
  sk: say(m, "sk"),
});

const experiment: Schemas["Experiment"] = {
  id: "0190a0b0-0000-7000-8000-000000000001",
  name: "spring-hero",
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

const readout: Schemas["Readout"] = {
  as_of: "2026-10-22T00:00:00Z",
  decides_from: "2026-10-23T00:00:00Z",
  final: false,
  min_converters: 100,
  state: { state: "collecting", need: "evidence" },
  control: arm(140, 0.4),
  variant: arm(150, 0.6),
};

const stopped = (
  reason: Schemas["StopReason"],
  state: Schemas["ReadoutState"],
  r: Partial<Schemas["Readout"]> = {},
) => ({
  experiment: {
    ...experiment,
    status: "stopped" as const,
    stop_reason: reason,
    stopped_at: "2026-10-21T12:00:00Z",
  },
  readout: { ...readout, ...r, state },
});

describe("stop sentences", () => {
  const at = (reason: Schemas["StopReason"]) => (l: Locale) =>
    stopMessage(stopped(reason, readout.state).experiment, l);

  it("says when and why every stop happened", () => {
    expect(
      (["manual", "promoted", "srm", "harm", "max_duration"] as const).map((r) => sentences(at(r))),
    ).toEqual([
      {
        en: "Ended by hand on Oct 21, 2026.",
        cs: "Ukončen ručně 21. 10. 2026.",
        sk: "Ukončený ručne 21. 10. 2026.",
      },
      {
        en: "Ended on Oct 21, 2026 when the new version was published.",
        cs: "Skončil 21. 10. 2026 při zveřejnění nové verze.",
        sk: "Skončil 21. 10. 2026 pri zverejnení novej verzie.",
      },
      {
        en: "Ended automatically on Oct 21, 2026 because the two groups of visitors were not equally large.",
        cs: "Automaticky ukončen 21. 10. 2026, protože skupiny návštěvníků nebyly stejně velké.",
        sk: "Automaticky ukončený 21. 10. 2026, pretože skupiny návštevníkov neboli rovnako veľké.",
      },
      {
        en: "Ended automatically on Oct 21, 2026 because the new version was very likely reducing purchases.",
        cs: "Automaticky ukončen 21. 10. 2026, protože nová verze s vysokou pravděpodobností snižovala počet nákupů.",
        sk: "Automaticky ukončený 21. 10. 2026, pretože nová verzia s vysokou pravdepodobnosťou znižovala počet nákupov.",
      },
      {
        en: "Ended automatically on Oct 21, 2026 at the 56-day limit.",
        cs: "Automaticky ukončen 21. 10. 2026 po dosažení limitu 56 dní.",
        sk: "Automaticky ukončený 21. 10. 2026 po dosiahnutí limitu 56 dní.",
      },
    ]);
  });

  it("has nothing to say about an experiment that has not stopped", () => {
    expect(stopMessage(experiment, "en")).toBeUndefined();
  });
});

describe("what the variant changes", () => {
  it("names hero text, a theme version by number, a look, or a part of the theme", () => {
    const of = (change: Schemas["ExperimentChange"]) => () =>
      changeMessage({ ...experiment, change });
    expect(say(of(experiment.change), "en")).toBe("Text on the home page");
    expect(
      sentences(
        of({
          kind: "theme",
          revision_id: "0190a0b0-0000-7000-8000-000000000009",
          revision_number: 12,
        }),
      ),
    ).toEqual({
      en: "Theme version 12",
      cs: "Verze vzhledu 12",
      sk: "Verzia vzhľadu 12",
    });
    expect(say(of({ kind: "component" }), "cs")).toBe("Část vzhledu");
    expect(sentences(of({ kind: "look", tokens: { colors: { buy: "#7a1f1f" } } }))).toEqual({
      en: "Colours, fonts and corners",
      cs: "Barvy, písma a zaoblení",
      sk: "Farby, písma a zaoblenie",
    });
  });
});

describe("the chance to be the better version", () => {
  it("never rounds up to certainty", () => {
    expect(flooredChance(0.99981, "en")).toBe("99.9%");
    expect(flooredChance(0.9971, "en")).toBe("99.7%");
  });
});

describe("expected loss", () => {
  it("reads a lost conversion rate as purchases per 1,000 visitors", () => {
    expect(perThousand(0.0004, "en")).toBe("0.4");
    expect(perThousand(0.0123, "cs")).toBe("12,3");
  });
});

describe("hero copy from the form", () => {
  it("keeps the texts filled in every market language, trimmed", () => {
    expect(
      heroCopy(
        {
          cs: { title: " Nová kolekce ", subtitle: "", cta: "Nakupovat" },
          sk: { title: "Nová kolekcia", subtitle: "   ", cta: "Nakupovať" },
        },
        ["cs", "sk"],
      ),
    ).toEqual({
      copy: {
        title: { cs: "Nová kolekce", sk: "Nová kolekcia" },
        cta: { cs: "Nakupovat", sk: "Nakupovať" },
      },
    });
  });

  it("is empty when every text is empty", () => {
    expect(heroCopy({ cs: { title: " ", subtitle: "", cta: "" } }, ["cs", "sk"])).toEqual({
      copy: undefined,
    });
    expect(heroCopy({}, ["cs", "sk"])).toEqual({ copy: undefined });
  });

  it("refuses a text filled in only some market languages, on each empty one", () => {
    const input = heroCopy(
      {
        cs: { title: "Podzimní výprodej", subtitle: "", cta: "Vybrat si" },
        sk: { title: "", subtitle: "", cta: "Vybrať si" },
      },
      ["cs", "sk"],
    );
    const missing = "missing" in input ? input.missing : {};
    expect(Object.keys(missing)).toEqual(["sk"]);
    expect(Object.keys(missing.sk ?? {})).toEqual(["title"]);
    expect(sentences(() => missing.sk?.title)).toEqual({
      en: "Fill in this text too, or leave it empty in every language.",
      cs: "Vyplňte i tento text, nebo ho nechte prázdný ve všech jazycích.",
      sk: "Vyplňte aj tento text, alebo ho nechajte prázdny vo všetkých jazykoch.",
    });

    const untouched = heroCopy({ cs: { title: "Podzimní výprodej", subtitle: "", cta: "" } }, [
      "cs",
      "sk",
    ]);
    expect("missing" in untouched && Object.keys(untouched.missing)).toEqual(["sk"]);
  });
});

describe("estimateMessage", () => {
  const estimate = (weeks: number | null, fits: boolean) => (part: "title" | "body") =>
    sentences(
      (locale) =>
        estimateMessage(
          { buyers: weeks ? 100 : 0, days: 56, weeks, fits, cookie_page_ready: true },
          locale,
        )[part],
    );

  it("names the time to the first possible result, in the right word form", () => {
    expect(estimate(4, true)("title")).toEqual({
      en: "The first result is possible in about 4 weeks",
      cs: "První výsledek může být asi za 4 týdny",
      sk: "Prvý výsledok môže byť asi za 4 týždne",
    });
    expect(estimate(8, true)("title").sk).toBe("Prvý výsledok môže byť asi za 8 týždňov");
  });

  it("says honestly that the shop is too small for a test, and what to do", () => {
    const long = estimate(41, false);
    expect(long("title").en).toBe("Too few people buy for a test now");
    expect(long("body").en).toContain("in about 41 weeks, but every test ends after 8 weeks");
    expect(long("body").en).toContain("use it without a test");
  });

  it("gives no number to a shop without buyers", () => {
    const none = estimate(null, false);
    expect(none("title").en).toBe("We cannot say yet how long it would take");
    expect(none("body").en).not.toMatch(/week.*0|0 weeks/);
  });
});

describe("testableVersions", () => {
  const version = (id: string, change: string): Schemas["RevisionSummary"] => ({
    id,
    number: 1,
    change,
    status: "ready",
    artifact_id: "a1",
    active: false,
    origin: "upload",
    has_source: true,
    failures: [],
    created_by: "",
    created_at: "2026-12-24T10:00:00Z",
    status_changed_at: "2026-12-24T10:00:00Z",
  });
  const versions = [version("ai", "ai"), version("upload", "upload")];

  it("offers nothing until both the versions and the AI runs are known", () => {
    expect(testableVersions(versions, undefined)).toBeUndefined();
    expect(testableVersions(undefined, [])).toBeUndefined();
  });

  it("offers an AI version once its run is accepted", () => {
    const offered = (status: string) =>
      testableVersions(versions, [{ revision_id: "ai", status }])?.map((v) => v.id);
    expect(offered("succeeded")).toEqual(["upload"]);
    expect(offered("accepted")).toEqual(["ai", "upload"]);
  });
});

describe("tests in preparation", () => {
  const NOW = new Date("2026-12-24T12:00:00Z");
  const run = (n: number, status: string, more: Partial<Schemas["AiThemeRunSummary"]> = {}) =>
    ({
      id: `run-${n}`,
      chain_id: "run-1",
      status,
      test_goal: "add_to_cart",
      revision_id: `version-${n}`,
      updated_at: "2026-12-24T10:00:00Z",
      ...more,
    }) as Schemas["AiThemeRunSummary"];
  const testOf = (revision_id: string) =>
    ({ change: { kind: "theme", revision_id, revision_number: 1 } }) as Schemas["Experiment"];
  const old = { updated_at: "2026-12-17T11:59:00Z" };
  const listed = (
    runs: Schemas["AiThemeRunSummary"][],
    experiments: Schemas["Experiment"][] = [],
  ) => inPreparation(runs, experiments, NOW).map((r) => r.id);

  it.each([
    ["AI is working on it", [run(1, "running")], ["run-1"]],
    ["it waits for the merchant, however long", [run(1, "succeeded", old)], ["run-1"]],
    ["only its newest step is shown", [run(2, "running"), run(1, "succeeded")], ["run-2"]],
    ["it failed this week", [run(1, "failed")], ["run-1"]],
    ["it failed more than 7 days ago", [run(1, "failed", old)], []],
    ["it was discarded", [run(1, "discarded")], []],
    ["an earlier step is left", [run(2, "discarded"), run(1, "succeeded")], ["run-1"]],
    ["an old failure hides no step", [run(2, "failed", old), run(1, "succeeded")], ["run-1"]],
    ["it is a normal edit", [run(1, "succeeded", { test_goal: null })], []],
  ])("%s", (_, runs, expected) => {
    expect(listed(runs)).toEqual(expected);
  });

  it("a used version leaves the list, a later change of it comes back", () => {
    const used = [testOf("version-2")];
    expect(listed([run(2, "accepted"), run(1, "succeeded")], used)).toEqual([]);
    expect(listed([run(3, "succeeded"), run(2, "accepted"), run(1, "succeeded")], used)).toEqual([
      "run-3",
    ]);
  });
});
