import * as i18n from "@solid-primitives/i18n";
import { describe, expect, it } from "vitest";
import { cs } from "../i18n/cs.ts";
import { en } from "../i18n/en.ts";
import { flatTexts } from "../i18n/flat.ts";
import { sk } from "../i18n/sk.ts";
import type { Schemas } from "./api.ts";
import {
  changeMessage,
  estimateMessage,
  heroCopy,
  inPreparation,
  type Message,
  perThousand,
  readoutMessage,
  stopMessage,
  testableVersions,
} from "./experiments.ts";

const dictionaries = { cs, sk, en };
type Locale = keyof typeof dictionaries;

function say(m: (locale: Locale) => Message | undefined, locale: Locale): string {
  const t = i18n.translator(() => flatTexts(dictionaries[locale]), i18n.resolveTemplate);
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

const running = (state: Schemas["ReadoutState"], r: Partial<Schemas["Readout"]> = {}) => ({
  experiment,
  readout: { ...readout, ...r, state },
});

describe("readout sentences", () => {
  it("says a draft has not started", () => {
    const draft = { ...experiment, status: "draft" as const, started_at: null };
    expect(sentences((l) => readoutMessage({ experiment: draft, readout: null }, l))).toEqual({
      en: "Not started yet.",
      cs: "Experiment ještě neběží.",
      sk: "Experiment ešte nebeží.",
    });
  });

  it("names the first day a result is possible while it is too early", () => {
    const d = running({ state: "collecting", need: "time" });
    expect(sentences((l) => readoutMessage(d, l))).toEqual({
      en: "Look again on Oct 23, 2026. The test is still collecting data, there is no result before that.",
      cs: "Podívejte se znovu 23. 10. 2026. Data se ještě sbírají, dřív výsledek nebude.",
      sk: "Pozrite sa znova 23. 10. 2026. Údaje sa ešte zbierajú, skôr výsledok nebude.",
    });
  });

  it("quotes the buyers each version needs and has so far", () => {
    const d = running(
      { state: "collecting", need: "converters" },
      { control: arm(87, 0.3), variant: arm(112, 0.7) },
    );
    expect(sentences((l) => readoutMessage(d, l))).toEqual({
      en: "Collecting data. Each version needs at least 100 buyers; so far the current version has 87 and the new one 112.",
      cs: "Sbírají se data. Každá verze potřebuje alespoň 100 kupujících, zatím jich má současná verze 87 a nová 112.",
      sk: "Zbierajú sa údaje. Každá verzia potrebuje aspoň 100 kupujúcich, zatiaľ ich má súčasná verzia 87 a nová 112.",
    });
  });

  it("says neither version leads while the evidence is unclear", () => {
    const d = running({ state: "collecting", need: "evidence" });
    expect(sentences((l) => readoutMessage(d, l))).toEqual({
      en: "Collecting data. Neither version is clearly ahead yet.",
      cs: "Sbírají se data. Zatím není jasné, která verze je lepší.",
      sk: "Zbierajú sa údaje. Zatiaľ nie je jasné, ktorá verzia je lepšia.",
    });
  });

  it("names a winning variant with its chance to be better", () => {
    const d = running(
      { state: "winner", arm: "variant" },
      { control: arm(140, 0.0029), variant: arm(190, 0.9971) },
    );
    expect(sentences((l) => readoutMessage(d, l))).toEqual({
      en: "The new version sells better: 99.7% chance it is the better version.",
      cs: "Nová verze prodává lépe: s pravděpodobností 99,7 % je to lepší verze.",
      sk: "Nová verzia predáva lepšie: s pravdepodobnosťou 99,7 % je to lepšia verzia.",
    });
  });

  it("tells the merchant to keep a winning current version, never rounding up to certainty", () => {
    const d = running(
      { state: "winner", arm: "control" },
      { control: arm(190, 0.99981), variant: arm(140, 0.00019) },
    );
    expect(sentences((l) => readoutMessage(d, l))).toEqual({
      en: "The current version sells better: 99.9% chance it is the better version. Keep it.",
      cs: "Současná verze prodává lépe: s pravděpodobností 99,9 % je to lepší verze. Ponechte ji.",
      sk: "Súčasná verzia predáva lepšie: s pravdepodobnosťou 99,9 % je to lepšia verzia. Ponechajte ju.",
    });
  });

  it("says equivalent versions cost nothing to keep", () => {
    const d = running({ state: "no_difference", basis: "equivalent" });
    expect(sentences((l) => readoutMessage(d, l))).toEqual({
      en: "Both versions sell about the same. Keeping the current version costs nothing.",
      cs: "Obě verze prodávají zhruba stejně. Ponechat současnou verzi nic nestojí.",
      sk: "Obe verzie predávajú približne rovnako. Ponechať súčasnú verziu nič nestojí.",
    });
  });

  it("says an ended experiment found no clear difference", () => {
    const d = running({ state: "no_difference", basis: "ended" }, { final: true });
    expect(sentences((l) => readoutMessage(d, l))).toEqual({
      en: "The experiment ended without a clear difference. Keep the current version.",
      cs: "Experiment skončil bez jasného rozdílu. Ponechte současnou verzi.",
      sk: "Experiment sa skončil bez jasného rozdielu. Ponechajte súčasnú verziu.",
    });
  });
});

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

describe("readout sentences of a stopped experiment", () => {
  it("distrusts an experiment stopped for an uneven split before anything else", () => {
    const d = stopped("srm", { state: "collecting", need: "evidence" }, { final: true });
    expect(sentences((l) => readoutMessage(d, l))).toEqual({
      en: "Visitors were not split as planned, so these results cannot be trusted.",
      cs: "Návštěvníci nebyli rozděleni podle plánu, výsledkům proto nelze věřit.",
      sk: "Návštevníci neboli rozdelení podľa plánu, výsledkom preto nemožno veriť.",
    });
  });

  it("says it stopped before there was enough data once every purchase window closed", () => {
    for (const need of ["time", "converters", "evidence"] as const) {
      const d = stopped("manual", { state: "collecting", need }, { final: true });
      expect(sentences((l) => readoutMessage(d, l))).toEqual({
        en: "The experiment stopped before there was enough data for a decision.",
        cs: "Experiment skončil bez dostatku dat pro rozhodnutí.",
        sk: "Experiment sa skončil bez dostatku údajov na rozhodnutie.",
      });
    }
  });

  it("still names the first possible result of an experiment stopped after two weeks", () => {
    const d = stopped("manual", { state: "collecting", need: "time" });
    expect(sentences((l) => readoutMessage(d, l))).toEqual({
      en: "Look again on Oct 23, 2026. The test is still collecting data, there is no result before that.",
      cs: "Podívejte se znovu 23. 10. 2026. Data se ještě sbírají, dřív výsledek nebude.",
      sk: "Pozrite sa znova 23. 10. 2026. Údaje sa ešte zbierajú, skôr výsledok nebude.",
    });
  });

  it("says at once that it stopped too early for any result", () => {
    const d = stopped("manual", { state: "collecting", need: "time" }, { decides_from: null });
    expect(sentences((l) => readoutMessage(d, l))).toEqual({
      en: "The experiment stopped before there was enough data for a decision.",
      cs: "Experiment skončil bez dostatku dat pro rozhodnutí.",
      sk: "Experiment sa skončil bez dostatku údajov na rozhodnutie.",
    });
  });

  it("keeps counting the last week of visitors after the stop", () => {
    const d = stopped(
      "manual",
      { state: "collecting", need: "converters" },
      { control: arm(98, 0.4), variant: arm(99, 0.6) },
    );
    expect(say((l) => readoutMessage(d, l), "en")).toBe(
      "Collecting data. Each version needs at least 100 buyers; so far the current version has 98 and the new one 99.",
    );
  });

  it("names a winner that appeared after the stop", () => {
    const d = stopped(
      "max_duration",
      { state: "winner", arm: "variant" },
      { final: true, control: arm(140, 0.003), variant: arm(190, 0.997) },
    );
    expect(say((l) => readoutMessage(d, l), "en")).toBe(
      "The new version sells better: 99.7% chance it is the better version.",
    );
  });
});

describe("stop sentences", () => {
  const at = (reason: Schemas["StopReason"]) => (l: Locale) =>
    stopMessage(stopped(reason, readout.state).experiment, l);

  it("says when and why every stop happened", () => {
    expect(
      (["manual", "promoted", "srm", "harm", "max_duration"] as const).map((r) => sentences(at(r))),
    ).toEqual([
      {
        en: "Stopped manually on Oct 21, 2026.",
        cs: "Zastaveno ručně 21. 10. 2026.",
        sk: "Zastavené ručne 21. 10. 2026.",
      },
      {
        en: "Stopped on Oct 21, 2026 when the new version was published.",
        cs: "Zastaveno 21. 10. 2026 při zveřejnění nové verze.",
        sk: "Zastavené 21. 10. 2026 pri zverejnení novej verzie.",
      },
      {
        en: "Stopped automatically on Oct 21, 2026 because the two groups of visitors were not equally large.",
        cs: "Automaticky zastaveno 21. 10. 2026, protože skupiny návštěvníků nebyly stejně velké.",
        sk: "Automaticky zastavené 21. 10. 2026, pretože skupiny návštevníkov neboli rovnako veľké.",
      },
      {
        en: "Stopped automatically on Oct 21, 2026 because the new version was very likely reducing purchases.",
        cs: "Automaticky zastaveno 21. 10. 2026, protože nová verze s vysokou pravděpodobností snižovala počet nákupů.",
        sk: "Automaticky zastavené 21. 10. 2026, pretože nová verzia s vysokou pravdepodobnosťou znižovala počet nákupov.",
      },
      {
        en: "Stopped automatically on Oct 21, 2026 at the 56-day limit.",
        cs: "Automaticky zastaveno 21. 10. 2026 po dosažení limitu 56 dní.",
        sk: "Automaticky zastavené 21. 10. 2026 po dosiahnutí limitu 56 dní.",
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
  const estimate = (weeks: number | null, fits: boolean) =>
    sentences((locale) =>
      estimateMessage({ buyers: weeks ? 100 : 0, days: 56, weeks, fits }, locale),
    );

  it("names the weeks to the first possible result", () => {
    expect(estimate(4, true)).toEqual({
      en: "Estimate: the first result is possible after about 4 weeks.",
      cs: "Odhad: první výsledek je možný asi po 4 týdnech.",
      sk: "Odhad: prvý výsledok je možný asi po 4 týždňoch.",
    });
  });

  it("says when the 56-day limit comes first, and that the test may still start", () => {
    const { en } = estimate(17, false);
    expect(en).toContain("about 17 weeks, but every test stops after 56 days");
    expect(en).toContain("You can still start it.");
  });

  it("gives no number to a shop without buyers", () => {
    expect(estimate(null, false).en).toMatch(/^No estimate is possible yet/);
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
