import { Alert, buttonClass, Card, EmptyState, PermissionDenied, Radio } from "@platform/ui";
import { A, useNavigate, useParams, useSearchParams } from "@solidjs/router";
import { createQuery } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { EstimateNote } from "../components/EstimateNote.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import {
  emptyDraft,
  RequestForm,
  ThemeAiEditor,
  WorkingNote,
} from "../components/ThemeAiEditor.tsx";
import { t } from "../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../lib/api.ts";
import { TEST_GOALS, type TestGoal } from "../lib/experiments.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useThemeAiRuns, useThemeVersions } from "../lib/queries.ts";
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
          <GoalForm />
        </Show>
      }
    >
      {(chain) => <Prepared chain={chain} />}
    </Show>
  );
}

function GoalForm() {
  const navigate = useNavigate();
  const runs = useThemeAiRuns();
  const working = () => runs.data?.items.find((r) => RUN_ACTIVE.has(r.status));
  const [goal, setGoal] = createSignal<TestGoal>("add_to_cart");
  const [draft, setDraft] = createSignal(emptyDraft());
  return (
    <>
      <PageHeader
        title={t("experiments.goal.start")}
        description={t("experiments.goal.intro")}
        back={back()}
      />
      <div class="flex max-w-2xl flex-col gap-4">
        <EstimateNote />
        <Show when={working()}>{(run) => <WorkingNote run={run()} />}</Show>
        <Show
          when={runs.data?.provider !== "disabled"}
          fallback={<Alert tone="info">{t("experiments.goal.aiOff")}</Alert>}
        >
          <Card aria-label={t("experiments.goal.start")}>
            <RequestForm
              main
              label={t("experiments.goal.prompt")}
              hint={t("experiments.goal.promptHint")}
              submit={t("experiments.goal.submit")}
              draft={draft()}
              setDraft={setDraft}
              origin={{ test_goal: goal() }}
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
    </>
  );
}

function Prepared(props: { chain: string }) {
  const [search] = useSearchParams<{ run: string }>();
  const { can } = useMembership();
  const runs = useThemeAiRuns();
  const versions = useThemeVersions();
  const experiments = createQuery(() => ({
    queryKey: tenantKey("experiments"),
    queryFn: () => unwrap(api.GET("/admin/v1/experiments", { params: { header: tenantHeader() } })),
  }));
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
