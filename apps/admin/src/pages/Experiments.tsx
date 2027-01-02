import {
  Badge,
  Button,
  buttonClass,
  Card,
  EmptyState,
  Icon,
  linkClass,
  showToast,
} from "@platform/ui";
import { A, useParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createMemo, createSignal, For, type JSX, Show } from "solid-js";
import { ChangeView, Details } from "../components/experiment/Details.tsx";
import { post, ResultPanel, refreshTests, testName } from "../components/experiment/Result.tsx";
import { BeforeStart, Fact, Sentence, testsQuery } from "../components/experiment/Setup.tsx";
import { VersionPair } from "../components/experiment/Versions.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { PlanLacks } from "../components/Plan.tsx";
import { errorMessage, formatDate, locale, say, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { inPreparation, STATUS_TONE } from "../lib/experiments.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useThemeAiRuns } from "../lib/queries.ts";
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
  "font-semibold text-heading wrap-anywhere after:absolute after:inset-0 hover:text-accent-700 hover:underline";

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
  const list = createQuery(testsQuery);
  const runs = useThemeAiRuns();
  const tests = () => list.data?.items ?? [];
  const running = () => tests().find((e) => e.status === "running");
  const drafts = () => tests().filter((e) => e.status === "draft");
  const finished = () => tests().filter((e) => e.status === "stopped");
  const [shown, setShown] = createSignal(FINISHED_AT_ONCE);
  const preparing = createMemo(() =>
    list.data ? inPreparation(runs.data?.items ?? [], list.data.items) : [],
  );
  const newTest = () => (
    <Show when={can("admin")}>
      <A href="/experiments/new" class={buttonClass({ variant: "confirm" })}>
        <Icon name="plus" />
        {t("experiments.new")}
      </A>
    </Show>
  );

  return (
    <>
      <PageHeader
        title={t("experiments.title")}
        description={t("experiments.intro")}
        actions={newTest()}
      />
      <PlanLacks feature="experiments" class="mb-4" />
      <Show when={list.data} fallback={<QueryState query={list}>{() => null}</QueryState>}>
        <Show
          when={tests().length + preparing().length > 0}
          fallback={
            <Card aria-label={t("experiments.title")}>
              <EmptyState
                icon="chart"
                title={t("experiments.emptyTitle")}
                description={t("experiments.emptyBody")}
                action={newTest()}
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
    </>
  );
}

function PreparedTest(props: { detail: Schemas["ExperimentDetail"] }) {
  const { can } = useMembership();
  const qc = useQueryClient();
  const test = () => props.detail.experiment;
  const runs = useThemeAiRuns();
  const comparison = () => {
    const { change } = test();
    if (change.kind !== "theme") return undefined;
    return runs.data?.items.find((r) => r.test_goal && r.revision_id === change.revision_id);
  };
  const compared = () => {
    const { change } = test();
    return change.kind === "theme"
      ? t("experiments.setup.themeVersion", { number: String(change.revision_number) })
      : t(`experiments.setup.choices.${change.kind}`);
  };
  const start = createMutation(() => ({
    mutationFn: () => post("start", test().id),
    onSuccess: () =>
      showToast({ title: t("experiments.actions.started"), closeLabel: t("common.close") }),
    onSettled: () => refreshTests(qc, test().id, "start"),
  }));
  return (
    <div class="flex flex-col gap-4">
      <Card aria-label={t("experiments.setup.title")}>
        <Sentence kind={test().change.kind}>
          <Fact>{compared()}</Fact>
        </Sentence>
        <Show when={can("admin")}>
          <A href="/experiments/new" class={`${linkClass} mt-2 inline-block text-sm`}>
            {t("experiments.setup.change")}
          </A>
        </Show>
      </Card>
      <Card title={t("experiments.compare.both")}>
        <div class="flex flex-col gap-4">
          <VersionPair change={test().change} />
          <ChangeView experiment={test()} now={props.detail.hero_now ?? undefined} />
          <Show when={comparison()}>
            {(run) => (
              <p class="text-sm">
                <A href={`/experiments/new/${run().chain_id}?run=${run().id}`} class={linkClass}>
                  {t("experiments.compare.back")}
                </A>
              </p>
            )}
          </Show>
        </div>
      </Card>
      <Show when={can("admin")}>
        <BeforeStart
          plan={{ kind: "prepared", homeChanged: props.detail.home_changed ?? false }}
          starting={start.isPending}
          error={start.error}
          onStart={() => start.mutate()}
        />
      </Show>
    </div>
  );
}

function ExperimentPage(props: { id: string }) {
  const detail = createQuery(() => detailQuery(props.id));
  const experiment = () => detail.data?.experiment;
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
          <Show when={d().experiment.status !== "draft"} fallback={<PreparedTest detail={d()} />}>
            <div class="flex flex-col gap-4">
              <ResultPanel detail={d()} title={t("experiments.readout.title")} />
              <Details detail={d()} />
            </div>
          </Show>
        )}
      </Show>
    </>
  );
}
