import {
  Alert,
  buttonClass,
  Card,
  EmptyState,
  hintClass,
  LoadingState,
  PermissionDenied,
  Radio,
  SelectField,
  showToast,
  Tabs,
  TextField,
} from "@platform/ui";
import { A, useLocation, useNavigate, useParams, useSearchParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, type JSX, Match, onCleanup, Show, Switch } from "solid-js";
import { EstimateNote } from "../components/EstimateNote.tsx";
import { HERO_LABEL, localeName } from "../components/experiment/Details.tsx";
import { post, refreshTests } from "../components/experiment/Result.tsx";
import { BeforeStart, Sentence, testsQuery } from "../components/experiment/Setup.tsx";
import { homeQuery, VersionPair } from "../components/experiment/Versions.tsx";
import { HomeChange } from "../components/home/HomeChange.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { PlanLacks } from "../components/Plan.tsx";
import {
  emptyDraft,
  RequestForm,
  ThemeAiEditor,
  WorkingNote,
} from "../components/ThemeAiEditor.tsx";
import { say, t } from "../i18n/index.ts";
import { api, type Schemas, submission, tenantHeader, tenantId, unwrap } from "../lib/api.ts";
import {
  HERO_FIELDS,
  type HeroFields,
  heroCopy,
  TEST_GOALS,
  type TestGoal,
  testableVersions,
} from "../lib/experiments.ts";
import { HERO_LIMITS } from "../lib/home-page.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useMarkets, useThemeAiRuns, useThemeVersions } from "../lib/queries.ts";
import type { Planned } from "../lib/test-setup.ts";
import { RUN_ACTIVE } from "../lib/themes.ts";

const back = () => ({ href: "/experiments", label: t("experiments.title") });

export default function NewTest() {
  const params = useParams();
  const { can } = useMembership();
  return (
    <Show
      when={params.chain}
      keyed
      fallback={
        <Show
          when={can("admin")}
          fallback={
            <PermissionDenied
              title={t("common.forbiddenTitle")}
              description={t("common.forbiddenDesc")}
            />
          }
        >
          <SetUp />
        </Show>
      }
    >
      {(chain) => <Prepared chain={chain} />}
    </Show>
  );
}

const CHOICES = ["home", "hero", "theme", "ai", "look"] as const;
type Choice = (typeof CHOICES)[number];

function SetUp() {
  const [search, setSearch] = useSearchParams<{ with: string; version: string }>();
  const home = createQuery(() => ({ ...homeQuery(true), refetchOnMount: "always" as const }));
  const chosen = () => CHOICES.find((choice) => choice === search.with);
  const kind = (): Choice => chosen() ?? (home.data?.draft ? "home" : "hero");
  const versions = useThemeVersions();
  const runs = useThemeAiRuns();
  const others = () =>
    testableVersions(versions.data?.items, runs.data?.items)?.filter((v) => !v.active);
  const version = () => others()?.find((v) => v.id === search.version) ?? others()?.[0];
  const choice = () => (
    <div class="inline-block max-w-full align-middle">
      <SelectField
        label={t("experiments.setup.b")}
        hideLabel
        value={kind()}
        onChange={(value) => setSearch({ with: value, version: undefined }, { replace: true })}
        options={CHOICES.map((c) => ({ value: c, label: t(`experiments.setup.choices.${c}`) }))}
      />
    </div>
  );
  return (
    <>
      <PageHeader
        title={t("experiments.setup.title")}
        description={t("experiments.setup.lead")}
        back={back()}
      />
      <PlanLacks feature="experiments" class="mb-4" />
      <Show
        when={chosen() || home.data || home.isError}
        fallback={<LoadingState label={t("common.loading")} />}
      >
        <div class="flex flex-col gap-4">
          <Card aria-label={t("experiments.setup.title")}>
            <Sentence kind={kind()}>
              {choice()}
              <Show when={kind() === "theme" && (others()?.length ?? 0) > 1}>
                <div class="ml-1.5 inline-block max-w-full align-middle">
                  <SelectField
                    label={t("experiments.setup.version")}
                    hideLabel
                    value={version()?.id ?? ""}
                    onChange={(id) => setSearch({ version: id }, { replace: true })}
                    options={(others() ?? []).map((v) => ({
                      value: v.id,
                      label: `${t("themes.version", { number: v.number })} · ${t(`themes.changes.${v.change as "fork"}`)} · ${t(`themes.statuses.${v.status}`)}`,
                    }))}
                  />
                </div>
              </Show>
            </Sentence>
          </Card>
          <Switch>
            <Match when={kind() === "ai"}>
              <GoalForm />
            </Match>
            <Match when={kind() === "look"}>
              <Card aria-label={t("experiments.change.look")}>
                <div class="flex flex-col items-start gap-3">
                  <p class="text-sm">{t("experiments.setup.lookHow")}</p>
                  <A href="/themes/look" class={buttonClass({ variant: "confirm" })}>
                    {t("experiments.setup.lookLink")}
                  </A>
                </div>
              </Card>
            </Match>
            <Match when={kind() === "hero"}>
              <TextTest home={home.data} />
            </Match>
            <Match when={kind() === "home"}>
              <Show when={home.data} fallback={<QueryState query={home}>{() => null}</QueryState>}>
                {(page) => {
                  const draft = () => page().draft;
                  return (
                    <NewVersions
                      change={draft() ? { kind: "home", ...pageOf(draft()) } : undefined}
                      plan={{ kind: "home", home: page() }}
                      request={() => ({
                        name: "home",
                        change: { kind: "home", draft: draft()?.id ?? "" },
                      })}
                    >
                      <HomeChange tested={pageOf(draft())} promoted={false} />
                      <Show when={draft()?.live_changed}>
                        <Alert tone="warning" title={t("homePage.oldDraftTitle")}>
                          {t("homePage.oldDraft")}
                        </Alert>
                      </Show>
                    </NewVersions>
                  );
                }}
              </Show>
            </Match>
            <Match when={kind() === "theme"}>
              <Show
                when={others()}
                fallback={
                  <>
                    <QueryState query={versions}>{() => null}</QueryState>
                    <Show when={runs.isError}>
                      <QueryState query={runs}>{() => null}</QueryState>
                    </Show>
                  </>
                }
              >
                <NewVersions
                  change={themeChange(version())}
                  plan={{ kind: "theme", version: version()?.id ?? "" }}
                  request={() => ({
                    name: `theme-v${version()?.number}`,
                    change: { kind: "theme", revision_id: version()?.id ?? "" },
                  })}
                />
              </Show>
            </Match>
          </Switch>
        </div>
      </Show>
    </>
  );
}

const pageOf = (draft: Schemas["StoredDraft"] | null | undefined) => ({
  hero: draft?.hero ?? {},
  sections: draft?.sections ?? [],
});
const themeChange = (v: Schemas["RevisionSummary"] | undefined) =>
  v && ({ kind: "theme", revision_id: v.id, revision_number: v.number } as const);

function NewVersions(props: {
  change: Schemas["ExperimentChange"] | undefined;
  plan: Planned;
  request: () => Schemas["NewExperiment"];
  onTexts?: () => void;
  language?: string;
  children?: JSX.Element;
}) {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const creation = submission();
  let open = true;
  onCleanup(() => {
    open = false;
  });
  const make = createMutation(() => ({
    mutationFn: async (then: "start" | "keep") => {
      const shop = tenantId();
      const body = props.request();
      const header = creation.header(body);
      const made = await unwrap(api.POST("/admin/v1/experiments", { params: { header }, body }));
      try {
        if (then === "start") await post("start", made.id, header);
      } finally {
        await refreshTests(qc, made.id, "start");
      }
      creation.done();
      if (!open || tenantId() !== shop) return;
      navigate(`/experiments/${made.id}`);
      showToast({
        title: t(then === "start" ? "experiments.actions.started" : "experiments.form.created"),
        closeLabel: t("common.close"),
      });
    },
    onError: () => qc.invalidateQueries({ queryKey: tenantKey("home-live") }),
  }));
  const waits = (then: "start" | "keep") => make.isPending && make.variables === then;
  return (
    <>
      <Show when={props.change}>
        {(change) => (
          <Card title={t("experiments.compare.both")}>
            <div class="flex flex-col gap-4">
              <VersionPair change={change()} language={props.language} />
              {props.children}
            </div>
          </Card>
        )}
      </Show>
      <BeforeStart
        plan={props.plan}
        starting={waits("start")}
        preparing={waits("keep")}
        error={make.error}
        onStart={() => make.mutate("start")}
        onPrepare={() => make.mutate("keep")}
        onTexts={props.onTexts}
      />
    </>
  );
}

const NO_TEXTS: HeroFields = { title: "", subtitle: "", cta: "" };

function TextTest(props: { home: Schemas["HomeEditor"] | undefined }) {
  const markets = useMarkets();
  const locales = () => [...new Set((markets.data?.items ?? []).flatMap((m) => m.locales))];
  const [texts, setTexts] = createSignal<Record<string, HeroFields>>({});
  const [language, setLanguage] = createSignal("");
  const opened = () => language() || locales()[0];
  const [checked, setChecked] = createSignal(false);
  const input = () => heroCopy(texts(), locales());
  const typed = (l: string, f: keyof HeroFields) => texts()[l]?.[f] ?? "";
  const now = (l: string, f: keyof HeroFields) =>
    props.home?.hero[f]?.[l] ?? props.home?.standard[f]?.[l] ?? "";
  const missing = (l: string, f: keyof HeroFields) => {
    const found = input();
    const message = checked() && "missing" in found ? found.missing[l]?.[f] : undefined;
    return message && say(message);
  };
  const shown = (): Schemas["HeroCopy"] =>
    Object.fromEntries(
      HERO_FIELDS.map((f) => [
        f,
        Object.fromEntries(
          locales()
            .map((l) => [l, typed(l, f).trim() || now(l, f)] as const)
            .filter(([, text]) => text),
        ),
      ]),
    );
  let card: HTMLDivElement | undefined;
  const toTexts = () => {
    const found = input();
    setChecked(true);
    if ("missing" in found) setLanguage(locales().find((l) => found.missing[l]) ?? "");
    requestAnimationFrame(() => {
      const field = card?.querySelector<HTMLElement>("[aria-invalid=true]");
      (field ?? card?.querySelector<HTMLElement>("input"))?.focus();
    });
  };
  return (
    <>
      <Card title={t("experiments.setup.texts")}>
        <div ref={card} class="flex max-w-2xl flex-col gap-4">
          <p class={hintClass}>{t("experiments.form.heroHint")}</p>
          <Show
            when={markets.data}
            fallback={<QueryState query={markets}>{() => null}</QueryState>}
          >
            <Tabs
              label={t("experiments.form.languages")}
              value={opened() ?? ""}
              onChange={setLanguage}
              items={locales().map((l) => ({
                value: l,
                label: localeName(l),
                content: () => (
                  <div class="flex flex-col gap-4">
                    <For each={HERO_FIELDS}>
                      {(f) => (
                        <TextField
                          label={t(HERO_LABEL[f])}
                          description={
                            now(l, f) && t("experiments.setup.today", { text: now(l, f) })
                          }
                          value={typed(l, f)}
                          onChange={(v) =>
                            setTexts((all) => ({ ...all, [l]: { ...NO_TEXTS, ...all[l], [f]: v } }))
                          }
                          error={missing(l, f)}
                          maxLength={HERO_LIMITS[f]}
                        />
                      )}
                    </For>
                  </div>
                ),
              }))}
            />
          </Show>
        </div>
      </Card>
      <NewVersions
        change={{ kind: "hero", hero: shown() }}
        plan={{ kind: "hero", texts: input() }}
        request={() => {
          const found = input();
          const hero = "copy" in found ? (found.copy ?? {}) : {};
          return { name: "home-text", change: { kind: "hero", hero } };
        }}
        onTexts={toTexts}
        language={opened()}
      />
    </>
  );
}

function GoalForm() {
  const navigate = useNavigate();
  const location = useLocation<{ aiPrompt: unknown; insightId: unknown }>();
  const text = (value: unknown) => (typeof value === "string" ? value : undefined);
  const insight = text(location.state?.insightId);
  const runs = useThemeAiRuns();
  const working = () => runs.data?.items.find((r) => RUN_ACTIVE.has(r.status));
  const [goal, setGoal] = createSignal<TestGoal>(insight ? "other" : "add_to_cart");
  const [draft, setDraft] = createSignal(emptyDraft(text(location.state?.aiPrompt)));
  return (
    <div class="flex max-w-2xl flex-col gap-4">
      <p class="text-sm text-muted-foreground">{t("experiments.goal.intro")}</p>
      <EstimateNote />
      <Show when={working()}>{(run) => <WorkingNote run={run()} />}</Show>
      <Show
        when={runs.data?.provider !== "disabled"}
        fallback={<Alert tone="info">{t("experiments.goal.aiOff")}</Alert>}
      >
        <Card aria-label={t("experiments.setup.choices.ai")}>
          <RequestForm
            main
            label={t("experiments.goal.prompt")}
            hint={t("experiments.goal.promptHint")}
            submit={t("experiments.goal.submit")}
            draft={draft()}
            setDraft={setDraft}
            origin={{ test_goal: goal(), insight_id: insight }}
            busy={Boolean(working())}
            onStarted={(run) => navigate(`/experiments/new/${run.chain_id}`)}
          >
            <fieldset class="flex flex-col gap-2">
              <legend class="mb-1 text-sm font-semibold text-heading">
                {t("experiments.goal.question")}
              </legend>
              <For each={TEST_GOALS}>
                {(g) => (
                  <Radio
                    name="test-goal"
                    value={g}
                    checked={goal() === g}
                    onChange={() => setGoal(g)}
                    label={t(`experiments.goal.goals.${g}`)}
                  />
                )}
              </For>
              <p class="text-sm text-muted-foreground">{t("experiments.goal.counted")}</p>
            </fieldset>
          </RequestForm>
        </Card>
      </Show>
    </div>
  );
}

function Prepared(props: { chain: string }) {
  const [search] = useSearchParams<{ run: string }>();
  const { can } = useMembership();
  const runs = useThemeAiRuns();
  const versions = useThemeVersions();
  const experiments = createQuery(testsQuery);
  const looks = createQuery(() => ({
    queryKey: tenantKey("look-versions"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/themes/look/versions", { params: { header: tenantHeader() } })),
  }));
  const first = () => runs.data?.items.findLast((r) => r.chain_id === props.chain);
  const live = () => versions.data?.items.find((v) => v.active);
  const shopChanged = () => {
    const [start, now] = [first(), live()];
    if (!start || !now) return false;
    const look = looks.data?.items.find((l) => l.live);
    return (
      start.base_revision_id !== now.id ||
      (look !== undefined && Date.parse(look.published_at) > Date.parse(start.created_at))
    );
  };
  const testOf = (version: string) =>
    experiments.data?.items.find(
      ({ change }) => change.kind === "theme" && change.revision_id === version,
    );
  const title = () => {
    const goal = first()?.test_goal;
    return goal && goal !== "other"
      ? t(`experiments.goal.goals.${goal}`)
      : t("experiments.compare.title");
  };
  return (
    <>
      <PageHeader title={title()} back={back()} />
      <Show when={runs.data} fallback={<QueryState query={runs}>{() => null}</QueryState>}>
        <Show
          when={first()}
          fallback={
            <Card aria-label={t("experiments.compare.title")}>
              <EmptyState
                icon="chart"
                title={t("experiments.compare.missing")}
                description={t("experiments.compare.missingBody")}
                action={
                  <A href="/experiments" class={buttonClass()}>
                    {t("experiments.title")}
                  </A>
                }
              />
            </Card>
          }
        >
          <Show
            when={versions.data}
            fallback={<QueryState query={versions}>{() => null}</QueryState>}
          >
            {(list) => (
              <ThemeAiEditor
                canEdit={can("admin")}
                versions={list().items}
                test={{
                  chain: props.chain,
                  run: search.run,
                  live: live(),
                  shopChanged: shopChanged(),
                  testOf,
                }}
              />
            )}
          </Show>
        </Show>
      </Show>
    </>
  );
}
