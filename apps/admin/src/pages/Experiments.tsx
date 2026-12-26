import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Card,
  Dialog,
  EmptyState,
  hintClass,
  LoadingState,
  linkClass,
  Radio,
  SelectField,
  showToast,
  Tabs,
  TextField,
} from "@platform/ui";
import { A, useNavigate, useParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createMemo, createSignal, createUniqueId, For, type JSX, Show } from "solid-js";
import { EstimateNote } from "../components/EstimateNote.tsx";
import { ChangeView, Details, HERO_LABEL, localeName } from "../components/experiment/Details.tsx";
import { ResultPanel, testName } from "../components/experiment/Result.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { errorMessage, formatDate, locale, say, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import {
  HERO_FIELDS,
  type HeroFields,
  heroCopy,
  inPreparation,
  STATUS_TONE,
  testableVersions,
} from "../lib/experiments.ts";
import { HERO_LIMITS } from "../lib/home-page.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useMarkets, useThemeAiRuns } from "../lib/queries.ts";
import { runTone } from "../lib/themes.ts";
import { resultOf } from "../lib/verdict.ts";

type Experiment = Schemas["Experiment"];
const FINISHED_AT_ONCE = 5;

const detailQuery = (id: string) => ({
  queryKey: tenantKey("experiment", id),
  queryFn: () =>
    unwrap(
      api.GET("/admin/v1/experiments/{id}", {
        params: { header: tenantHeader(), path: { id } },
      }),
    ),
});

export default function Experiments() {
  const params = useParams();
  return (
    <Show when={params.id} keyed fallback={<ExperimentList />}>
      {(id) => <ExperimentPage id={id} />}
    </Show>
  );
}

const titleClass =
  "font-semibold text-accent-700 wrap-anywhere after:absolute after:inset-0 hover:underline";

function Row(props: { href: string; title: string; aside?: JSX.Element; children?: JSX.Element }) {
  return (
    <li class="relative flex flex-wrap items-center justify-between gap-x-6 gap-y-1 px-4 py-3.5 hover:bg-subtle sm:px-5">
      <div class="flex min-w-0 flex-1 basis-60 flex-col gap-0.5 text-sm">
        <A href={props.href} class={titleClass}>
          {props.title}
        </A>
        {props.children}
      </div>
      {props.aside}
    </li>
  );
}

function RunningTest(props: { test: Experiment }) {
  const detail = createQuery(() => detailQuery(props.test.id));
  const title = () => (
    <A href={`/experiments/${props.test.id}`} class="hover:underline">
      {testName(props.test)}
    </A>
  );
  return (
    <Show
      when={detail.data}
      fallback={
        <Card title={title()}>
          <QueryState query={detail}>{() => null}</QueryState>
        </Card>
      }
    >
      {(d) => <ResultPanel detail={d()} title={title()} />}
    </Show>
  );
}

function FinishedTest(props: { test: Experiment }) {
  const detail = createQuery(() => detailQuery(props.test.id));
  const learned = () => {
    if (detail.data) return say(resultOf(detail.data, locale()).title);
    return detail.error ? errorMessage(detail.error) : t("common.loading");
  };
  return (
    <Row
      href={`/experiments/${props.test.id}`}
      title={testName(props.test)}
      aside={
        <span class="figures text-xs text-muted-foreground">
          {t("experiments.stoppedOn", { date: formatDate(props.test.stopped_at ?? "") })}
        </span>
      }
    >
      <p class="text-foreground">{learned()}</p>
      <p class="text-muted-foreground">
        {props.test.promoted_at
          ? t("experiments.list.usedB", { date: formatDate(props.test.promoted_at) })
          : t("experiments.list.usedA")}
      </p>
    </Row>
  );
}

function ExperimentList() {
  const { can } = useMembership();
  const [creating, setCreating] = createSignal(false);
  const list = createQuery(() => ({
    queryKey: tenantKey("experiments"),
    queryFn: () => unwrap(api.GET("/admin/v1/experiments", { params: { header: tenantHeader() } })),
  }));
  const runs = useThemeAiRuns();
  const tests = () => list.data?.items ?? [];
  const running = () => tests().find((e) => e.status === "running");
  const drafts = () => tests().filter((e) => e.status === "draft");
  const finished = () => tests().filter((e) => e.status === "stopped");
  const [shown, setShown] = createSignal(FINISHED_AT_ONCE);
  const preparing = createMemo(() =>
    list.data ? inPreparation(runs.data?.items ?? [], list.data.items) : [],
  );
  const newButtons = () => (
    <Show when={can("admin")}>
      <Button onClick={() => setCreating(true)}>{t("experiments.new")}</Button>
      <A href="/experiments/new" class={buttonClass({ variant: "confirm" })}>
        {t("experiments.goal.start")}
      </A>
    </Show>
  );

  return (
    <>
      <PageHeader
        title={t("experiments.title")}
        description={`${t("experiments.intro")} ${t("experiments.setup.consent")}`}
        actions={newButtons()}
      />
      <Show when={list.data} fallback={<QueryState query={list}>{() => null}</QueryState>}>
        <Show
          when={tests().length + preparing().length > 0}
          fallback={
            <Card aria-label={t("experiments.title")}>
              <EmptyState
                icon="chart"
                title={t("experiments.emptyTitle")}
                description={t("experiments.emptyBody")}
                action={<div class="flex flex-wrap justify-center gap-2">{newButtons()}</div>}
              />
            </Card>
          }
        >
          <div class="flex flex-col gap-4">
            <Show when={running()}>{(e) => <RunningTest test={e()} />}</Show>
            <Show when={preparing().length + drafts().length > 0}>
              <Card
                labelledBy="tests-prepared"
                title={t("experiments.list.prepared")}
                padding="none"
              >
                <ul class="divide-y divide-border">
                  <For each={preparing()}>
                    {(r) => (
                      <Row
                        href={`/experiments/new/${r.chain_id}`}
                        title={r.prompt}
                        aside={
                          <Badge tone={runTone(r.status)}>
                            {t(`themes.ai.statuses.${r.status as "queued"}`)}
                          </Badge>
                        }
                      >
                        <p class="text-muted-foreground">
                          {t(`experiments.goal.goals.${r.test_goal ?? "other"}`)}
                        </p>
                      </Row>
                    )}
                  </For>
                  <For each={drafts()}>
                    {(e) => (
                      <Row
                        href={`/experiments/${e.id}`}
                        title={testName(e)}
                        aside={
                          <Badge tone={STATUS_TONE.draft}>{t("experiments.status.draft")}</Badge>
                        }
                      >
                        <p class="text-muted-foreground">
                          {t("experiments.list.preparedOn", { date: formatDate(e.created_at) })}
                        </p>
                      </Row>
                    )}
                  </For>
                </ul>
              </Card>
            </Show>
            <Show when={finished().length > 0}>
              <Card
                labelledBy="tests-finished"
                title={t("experiments.list.finished")}
                padding="none"
                footer={
                  finished().length > shown() ? (
                    <Button onClick={() => setShown((n) => n + 2 * FINISHED_AT_ONCE)}>
                      {t("common.loadMore")}
                    </Button>
                  ) : undefined
                }
              >
                <ul class="divide-y divide-border">
                  <For each={finished().slice(0, shown())}>{(e) => <FinishedTest test={e} />}</For>
                </ul>
              </Card>
            </Show>
          </div>
        </Show>
      </Show>
      <Show when={can("admin")}>
        <CreateDialog open={creating()} onOpenChange={setCreating} />
      </Show>
    </>
  );
}

function CreateDialog(props: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const formId = createUniqueId();
  const markets = useMarkets();
  const revisions = createQuery(() => ({
    queryKey: tenantKey("theme-revisions"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/themes/revisions", { params: { header: tenantHeader() } })),
    enabled: props.open,
  }));
  const runs = createQuery(() => ({
    queryKey: tenantKey("theme-ai-runs"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/themes/ai-runs", { params: { header: tenantHeader() } })),
    enabled: props.open,
  }));
  const [name, setName] = createSignal("");
  const [kind, setKind] = createSignal<"hero" | "theme">("hero");
  const [hero, setHero] = createSignal<Record<string, HeroFields>>({});
  const [revision, setRevision] = createSignal("");
  const locales = () => [...new Set((markets.data?.items ?? []).flatMap((m) => m.locales))];
  const [language, setLanguage] = createSignal("");
  const shownLanguage = () => language() || locales()[0] || "";
  const versions = () => testableVersions(revisions.data?.items, runs.data?.items);
  const revisionId = () => (versions() && revision()) || versions()?.[0]?.id || "";
  const [checked, setChecked] = createSignal(false);
  const heroInput = () => heroCopy(hero(), locales());
  const missing = (l: string, f: keyof HeroFields) => {
    const input = heroInput();
    const message = checked() && "missing" in input ? input.missing[l]?.[f] : undefined;
    return message && say(message);
  };
  const text = (l: string, f: keyof HeroFields) => hero()[l]?.[f] ?? "";
  const setText = (l: string, f: keyof HeroFields, v: string) =>
    setHero((h) => ({ ...h, [l]: { title: "", subtitle: "", cta: "", ...h[l], [f]: v } }));
  const heroFields = (l: string) => (
    <div class="flex flex-col gap-4 pt-4">
      <For each={HERO_FIELDS}>
        {(f) => (
          <TextField
            label={t(HERO_LABEL[f])}
            value={text(l, f)}
            onChange={(v) => setText(l, f, v)}
            error={missing(l, f)}
            maxLength={HERO_LIMITS[f]}
          />
        )}
      </For>
    </div>
  );
  const creation = submission();

  const create = createMutation(() => ({
    mutationFn: (copy: Schemas["HeroCopy"] | undefined) => {
      const body: Schemas["NewExperiment"] = {
        name: name().trim(),
        change:
          kind() === "hero"
            ? { kind: "hero", hero: copy ?? {} }
            : { kind: "theme", revision_id: revisionId() },
      };
      return unwrap(
        api.POST("/admin/v1/experiments", { params: { header: creation.header(body) }, body }),
      );
    },
    onSuccess: async (e: Experiment) => {
      creation.done();
      setName("");
      setHero({});
      setChecked(false);
      setRevision("");
      props.onOpenChange(false);
      await qc.invalidateQueries({ queryKey: tenantKey("experiments") });
      navigate(`/experiments/${e.id}`);
      showToast({ title: t("experiments.form.created"), closeLabel: t("common.close") });
    },
  }));
  const nameError = () =>
    create.error instanceof ApiError && create.error.code === "invalid_experiment_name"
      ? errorMessage(create.error)
      : undefined;

  return (
    <Dialog
      open={props.open}
      onOpenChange={props.onOpenChange}
      title={t("experiments.form.title")}
      closeLabel={t("common.close")}
      footer={
        <>
          <Button onClick={() => props.onOpenChange(false)}>{t("common.cancel")}</Button>
          <Button
            type="submit"
            form={formId}
            variant="confirm"
            loading={create.isPending}
            disabled={kind() === "theme" && !revisionId()}
          >
            {t("experiments.form.submit")}
          </Button>
        </>
      }
    >
      <form
        id={formId}
        class="flex flex-col gap-5"
        onSubmit={(e) => {
          e.preventDefault();
          const input = heroInput();
          if (kind() === "hero" && "missing" in input) {
            const form = e.currentTarget;
            setChecked(true);
            if (!input.missing[shownLanguage()])
              setLanguage(locales().find((l) => input.missing[l]) ?? "");
            requestAnimationFrame(() =>
              form.querySelector<HTMLElement>("[aria-invalid=true]")?.focus(),
            );
            return;
          }
          create.mutate("copy" in input ? input.copy : undefined);
        }}
      >
        <TextField
          label={t("experiments.form.name")}
          description={t("experiments.form.nameHint")}
          value={name()}
          onChange={setName}
          error={nameError()}
          required
          maxLength={64}
          autocomplete="off"
        />
        <fieldset class="flex flex-col gap-2">
          <legend class="mb-1 text-sm font-semibold text-heading">
            {t("experiments.form.kind")}
          </legend>
          <Radio
            name={`${formId}-kind`}
            value="hero"
            checked={kind() === "hero"}
            onChange={() => setKind("hero")}
            label={t("experiments.form.hero")}
          />
          <Radio
            name={`${formId}-kind`}
            value="theme"
            checked={kind() === "theme"}
            onChange={() => setKind("theme")}
            label={t("experiments.form.theme")}
          />
        </fieldset>
        <Show
          when={kind() === "hero"}
          fallback={
            <Show
              when={versions()}
              fallback={
                <Show
                  when={revisions.error ?? runs.error}
                  fallback={<LoadingState label={t("common.loading")} />}
                >
                  {(error) => <Alert tone="error">{errorMessage(error())}</Alert>}
                </Show>
              }
            >
              {(items) => (
                <Show
                  when={items().length > 0}
                  fallback={
                    <Alert tone="info">
                      {t("experiments.form.noRevisions")}{" "}
                      <A href="/themes" class={linkClass}>
                        {t("experiments.form.themesLink")}
                      </A>
                    </Alert>
                  }
                >
                  <SelectField
                    label={t("experiments.form.revision")}
                    value={revisionId()}
                    onChange={setRevision}
                    options={items().map((r) => ({
                      value: r.id,
                      label: `${t("themes.version", { number: r.number })} · ${t(`themes.changes.${r.change as "fork"}`)} · ${t(`themes.statuses.${r.status}`)}`,
                    }))}
                  />
                </Show>
              )}
            </Show>
          }
        >
          <p class={hintClass}>{t("experiments.form.heroHint")}</p>
          <Show when={markets.isError}>
            <Alert tone="error">{errorMessage(markets.error)}</Alert>
          </Show>
          <Show when={locales().length > 0}>
            <Tabs
              label={t("experiments.form.languages")}
              value={shownLanguage()}
              onChange={setLanguage}
              items={locales().map((l) => ({
                value: l,
                label: (
                  <>
                    {localeName(l)}
                    <Show when={HERO_FIELDS.some((f) => text(l, f).trim())}>
                      <span
                        class="ml-1 text-success-700 group-data-[selected]:text-current"
                        aria-hidden="true"
                      >
                        •
                      </span>
                    </Show>
                  </>
                ),
                content: () => heroFields(l),
              }))}
            />
          </Show>
        </Show>
        <Show when={create.error && !nameError()}>
          <Alert tone="error">{errorMessage(create.error)}</Alert>
        </Show>
      </form>
    </Dialog>
  );
}

function ExperimentPage(props: { id: string }) {
  const detail = createQuery(() => detailQuery(props.id));
  const experiment = () => detail.data?.experiment;
  const runs = useThemeAiRuns();
  const comparison = () => {
    const change = experiment()?.change;
    if (change?.kind !== "theme") return undefined;
    return runs.data?.items.find((r) => r.test_goal && r.revision_id === change.revision_id);
  };
  return (
    <>
      <PageHeader
        title={detail.data ? testName(detail.data.experiment) : t("experiments.title")}
        back={{ href: "/experiments", label: t("experiments.title") }}
        description={
          <Show when={experiment()}>
            {(e) => (
              <span class="flex flex-wrap items-center gap-x-3 gap-y-1">
                <Badge tone={STATUS_TONE[e().status]}>
                  {t(`experiments.status.${e().status}`)}
                </Badge>
                <Show when={e().started_at}>
                  {(at) => (
                    <span class="figures">
                      {t("experiments.startedOn", { date: formatDate(at()) })}
                    </span>
                  )}
                </Show>
                <Show when={e().stopped_at}>
                  {(at) => (
                    <span class="figures">
                      {t("experiments.stoppedOn", { date: formatDate(at()) })}
                    </span>
                  )}
                </Show>
              </span>
            )}
          </Show>
        }
      />
      {/* Mounted once, so a refetch updates the verdict's live region instead of replacing it. */}
      <Show when={detail.data} fallback={<QueryState query={detail}>{() => null}</QueryState>}>
        {(d) => (
          <div class="flex flex-col gap-4">
            <ResultPanel
              detail={d()}
              title={t(d().readout ? "experiments.readout.title" : "experiments.compare.both")}
            >
              <Show when={experiment()?.status === "draft"}>
                <EstimateNote />
                <p class="text-sm text-muted-foreground">{t("experiments.setup.consent")}</p>
                <ChangeView experiment={d().experiment} now={d().hero_now ?? undefined} />
                <Show when={comparison()}>
                  {(run) => (
                    <p class="text-sm">
                      <A
                        href={`/experiments/new/${run().chain_id}?run=${run().id}`}
                        class={linkClass}
                      >
                        {t("experiments.compare.back")}
                      </A>
                    </p>
                  )}
                </Show>
              </Show>
            </ResultPanel>
            <Show when={experiment()?.status !== "draft"}>
              <Details detail={d()} />
            </Show>
          </div>
        )}
      </Show>
    </>
  );
}
