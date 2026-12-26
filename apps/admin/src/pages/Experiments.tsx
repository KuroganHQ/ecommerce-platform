import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Card,
  Collapse,
  ConfirmDialog,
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
import { HomeChange } from "../components/home/HomeChange.tsx";
import { lostSections } from "../components/home/names.ts";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { LookChange } from "../components/theme/LookChange.tsx";
import { leftOut } from "../components/theme/PresetGallery.tsx";
import { errorMessage, formatDate, formatDateTime, locale, say, t } from "../i18n/index.ts";
import { formatNumber, formatPercent } from "../lib/analytics.ts";
import { ApiError, api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import {
  changeMessage,
  flooredChance,
  HERO_FIELDS,
  type HeroFields,
  heroCopy,
  inPreparation,
  perThousand,
  readoutMessage,
  STATUS_TONE,
  stopMessage,
  testableVersions,
} from "../lib/experiments.ts";
import { HERO_LIMITS } from "../lib/home-page.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useLook, useMarkets, useThemeAiRuns, useThemeVersion } from "../lib/queries.ts";
import { runTone } from "../lib/themes.ts";

type Experiment = Schemas["Experiment"];
type Detail = Schemas["ExperimentDetail"];
type Action = "start" | "stop" | "promote";

const HERO_LABEL = {
  title: "experiments.form.heroTitle",
  subtitle: "experiments.form.heroSubtitle",
  cta: "experiments.form.heroCta",
} as const;
const DONE = {
  start: "experiments.actions.started",
  stop: "experiments.actions.stopped",
  promote: "experiments.actions.promoted",
} as const;
const SMALLEST_SHOWN_LOSS = 0.0001;
const ARMS = ["control", "variant"] as const;

const wide = "hidden @2xl:table-cell";

const localeName = (code: string) => {
  const name = new Intl.DisplayNames([locale()], { type: "language" }).of(code) ?? code;
  return name.charAt(0).toLocaleUpperCase(locale()) + name.slice(1);
};
const fullName = (e: Experiment) =>
  e.version > 1 ? t("experiments.name", { name: e.name, version: String(e.version) }) : e.name;
const isError = (e: unknown, code: string) => e instanceof ApiError && e.code === code;
const heroOf = (c: Schemas["ExperimentChange"]) => (c.kind === "hero" ? c.hero : undefined);
const promotable = (e: Experiment) =>
  e.status === "running" || (e.status === "stopped" && !e.promoted_at);

export default function Experiments() {
  const params = useParams();
  return (
    <Show when={params.id} keyed fallback={<ExperimentList />}>
      {(id) => <ExperimentDetail id={id} />}
    </Show>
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
        description={t("experiments.intro")}
        actions={newButtons()}
      />
      <QueryState query={list}>
        {(data) => (
          <Show
            when={data.items.length + preparing().length > 0}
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
            <Card padding="none">
              <table class={tableClass} aria-label={t("experiments.title")}>
                <thead>
                  <tr>
                    <Th>{t("experiments.columns.name")}</Th>
                    <Th class={wide}>{t("experiments.columns.change")}</Th>
                    <Th>{t("experiments.columns.status")}</Th>
                    <Th class={wide}>{t("experiments.columns.started")}</Th>
                    <Th class={wide}>{t("experiments.columns.stopped")}</Th>
                  </tr>
                </thead>
                <tbody>
                  <For each={preparing()}>
                    {(r) => (
                      <tr class="relative hover:bg-subtle">
                        <td class={tdClass}>
                          <A
                            href={`/experiments/new/${r.chain_id}`}
                            class="line-clamp-2 font-semibold text-accent-700 wrap-anywhere after:absolute after:inset-0 hover:underline"
                          >
                            {r.prompt}
                          </A>
                          <span class="block text-xs text-muted-foreground @2xl:hidden">
                            {t(`experiments.goal.goals.${r.test_goal ?? "other"}`)}
                          </span>
                        </td>
                        <td class={`${tdClass} ${wide}`}>
                          {t(`experiments.goal.goals.${r.test_goal ?? "other"}`)}
                        </td>
                        <td class={tdClass}>
                          <Badge tone={runTone(r.status)}>
                            {t(`themes.ai.statuses.${r.status as "queued"}`)}
                          </Badge>
                        </td>
                        <td class={`${tdClass} ${wide} text-muted-foreground`}>—</td>
                        <td class={`${tdClass} ${wide} text-muted-foreground`}>—</td>
                      </tr>
                    )}
                  </For>
                  <For each={data.items}>
                    {(e) => (
                      <tr class="relative hover:bg-subtle">
                        <td class={tdClass}>
                          <A
                            href={`/experiments/${e.id}`}
                            class="font-semibold text-accent-700 wrap-anywhere after:absolute after:inset-0 hover:underline"
                          >
                            {fullName(e)}
                          </A>
                          <span class="block text-xs text-muted-foreground @2xl:hidden">
                            {say(changeMessage(e))}
                            <Show when={e.stopped_at ?? e.started_at}>
                              {(at) => (
                                <span class="figures block">
                                  {t(
                                    e.stopped_at
                                      ? "experiments.stoppedOn"
                                      : "experiments.startedOn",
                                    { date: formatDate(at()) },
                                  )}
                                </span>
                              )}
                            </Show>
                          </span>
                        </td>
                        <td class={`${tdClass} ${wide}`}>{say(changeMessage(e))}</td>
                        <td class={tdClass}>
                          <Badge tone={STATUS_TONE[e.status]}>
                            {t(`experiments.status.${e.status}`)}
                          </Badge>
                        </td>
                        <td class={`${tdClass} ${wide} figures text-muted-foreground`}>
                          {e.started_at ? formatDateTime(e.started_at) : "—"}
                        </td>
                        <td class={`${tdClass} ${wide} figures text-muted-foreground`}>
                          {e.stopped_at ? formatDateTime(e.stopped_at) : "—"}
                          <Show when={e.stop_reason}>
                            {(r) => (
                              <span class="block text-xs">{t(`experiments.stopShort.${r()}`)}</span>
                            )}
                          </Show>
                        </td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </Card>
          </Show>
        )}
      </QueryState>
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

function post(action: Action, id: string) {
  const init = { params: { header: tenantHeader(), path: { id } } };
  switch (action) {
    case "start":
      return unwrap(api.POST("/admin/v1/experiments/{id}/start", init));
    case "stop":
      return unwrap(api.POST("/admin/v1/experiments/{id}/stop", init));
    case "promote":
      return unwrap(api.POST("/admin/v1/experiments/{id}/promote", init));
  }
}

function ExperimentDetail(props: { id: string }) {
  const { can } = useMembership();
  const qc = useQueryClient();
  const key = () => tenantKey("experiment", props.id);
  const detail = createQuery(() => ({
    queryKey: key(),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/experiments/{id}", {
          params: { header: tenantHeader(), path: { id: props.id } },
        }),
      ),
  }));
  const [confirm, setConfirm] = createSignal<"stop" | "promote">();
  const action = createMutation(() => ({
    mutationFn: (a: Action) => post(a, props.id),
    onSuccess: (_: unknown, a: Action) =>
      showToast({ title: t(DONE[a]), closeLabel: t("common.close") }),
    onSettled: async (_d: unknown, _e: unknown, a: Action) => {
      setConfirm(undefined);
      await Promise.all([
        qc.invalidateQueries({ queryKey: tenantKey("experiments") }),
        qc.invalidateQueries({ queryKey: key() }),
        qc.invalidateQueries({ queryKey: tenantKey("look") }),
        qc.invalidateQueries({ queryKey: tenantKey("home-live") }),
        a === "promote" && qc.invalidateQueries({ queryKey: tenantKey("home-versions") }),
        a === "promote" && qc.invalidateQueries({ queryKey: tenantKey("look-versions") }),
        a === "promote" && qc.invalidateQueries({ queryKey: tenantKey("theme-revisions") }),
        a === "promote" && qc.invalidateQueries({ queryKey: tenantKey("insights") }),
      ]);
    },
  }));
  const pending = (a: Action) => action.isPending && action.variables === a;
  const reread = createMutation(() => ({
    mutationFn: () =>
      Promise.all([
        detail.refetch({ throwOnError: true }),
        qc.refetchQueries({ queryKey: tenantKey("home-live") }, { throwOnError: true }),
      ]),
  }));
  const askToPromote = () => {
    setConfirm("promote");
    if (experiment()?.change.kind === "home") reread.mutate();
  };

  const experiment = () => detail.data?.experiment;
  const nextTheme = useThemeVersion(() => {
    const change = experiment()?.change;
    return confirm() === "promote" && change?.kind === "theme" ? change.revision_id : undefined;
  });
  const runs = useThemeAiRuns();
  const comparison = () => {
    const change = experiment()?.change;
    if (change?.kind !== "theme") return undefined;
    return runs.data?.items.find((r) => r.test_goal && r.revision_id === change.revision_id);
  };
  const won = () => {
    const state = detail.data?.readout?.state;
    return state?.state === "winner" && state.arm === "variant";
  };
  const canPromote = (e: Experiment) => e.change.kind !== "component" && promotable(e);
  const promote = (e: Experiment) => {
    if (e.change.kind === "theme")
      return {
        label: t("experiments.actions.promoteTheme", { number: e.change.revision_number }),
        title: t("experiments.actions.promoteThemeTitle", { number: e.change.revision_number }),
        body: t("experiments.actions.promoteThemeBody", { number: e.change.revision_number }),
      };
    if (e.change.kind === "look")
      return {
        label: t("experiments.actions.promoteLook"),
        title: t("experiments.actions.promoteLookTitle"),
        body: t("experiments.actions.promoteLookBody"),
      };
    if (e.change.kind === "home")
      return {
        label: t("experiments.actions.promoteHome"),
        title: t("experiments.actions.promoteHomeTitle"),
        body: [
          detail.data?.home_changed ? t("experiments.actions.promoteHomeChanged") : "",
          t("experiments.actions.promoteHomeBody"),
        ]
          .filter(Boolean)
          .join(" "),
      };
    return {
      label: t("experiments.actions.promoteHero"),
      title: t("experiments.actions.promoteHeroTitle"),
      body: t("experiments.actions.promoteHeroBody"),
    };
  };

  const promoteQuestion = (d: Detail) => {
    if (reread.isPending) return t("common.loading");
    if (reread.isError) return t("experiments.actions.promoteUnchecked");
    return [
      say(readoutMessage(d, locale())),
      promote(d.experiment).body,
      lostSections(nextTheme),
      leftOut(nextTheme),
      d.experiment.status === "running" ? t("experiments.actions.promoteStops") : "",
    ]
      .filter(Boolean)
      .join(" ");
  };

  const decide = () => (
    <Show when={can("admin") && experiment()}>
      {(e) => (
        <Show when={e().status === "running" || canPromote(e())}>
          <div class="flex flex-wrap items-center gap-2">
            <Show when={canPromote(e())}>
              <Button
                variant={won() ? "confirm" : "default"}
                loading={pending("promote")}
                disabled={action.isPending}
                onClick={askToPromote}
              >
                {promote(e()).label}
              </Button>
            </Show>
            <Show when={e().status === "running"}>
              <Button
                variant="danger"
                category="secondary"
                loading={pending("stop")}
                disabled={action.isPending}
                onClick={() => setConfirm("stop")}
              >
                {t("experiments.actions.stop")}
              </Button>
            </Show>
            <Show when={e().status === "running" && canPromote(e())}>
              <span class="text-sm text-muted-foreground">
                {t(
                  detail.data?.readout?.state.state === "collecting"
                    ? "experiments.actions.endsUndecided"
                    : "experiments.actions.endsTest",
                )}
              </span>
            </Show>
          </div>
        </Show>
      )}
    </Show>
  );

  return (
    <>
      <PageHeader
        title={detail.data ? fullName(detail.data.experiment) : t("experiments.title")}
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
                      {t("experiments.startedOn", { date: formatDateTime(at()) })}
                    </span>
                  )}
                </Show>
                <Show when={e().stopped_at}>
                  {(at) => (
                    <span class="figures">
                      {t("experiments.stoppedOn", { date: formatDateTime(at()) })}
                    </span>
                  )}
                </Show>
              </span>
            )}
          </Show>
        }
        actions={
          <Show when={can("admin") && experiment()}>
            {(e) => (
              <Show when={e().status === "draft"}>
                <Button
                  variant="confirm"
                  loading={pending("start")}
                  disabled={action.isPending}
                  onClick={() => action.mutate("start")}
                >
                  {t("experiments.actions.start")}
                </Button>
              </Show>
            )}
          </Show>
        }
      />
      {/* Mounted once, so a refetch updates the readout's live region instead of replacing it. */}
      <Show when={detail.data} fallback={<QueryState query={detail}>{() => null}</QueryState>}>
        {(d) => {
          const e = () => d().experiment;
          return (
            <div class="flex flex-col gap-4">
              <Show when={action.error}>
                {(err) => (
                  <Alert tone="error">
                    {errorMessage(err())}
                    <Show when={isError(err(), "cookie_policy_outdated")}>
                      {" "}
                      <A href="/content/legal" class={linkClass}>
                        {t("experiments.cookieLink")}
                      </A>
                    </Show>
                    <Show when={isError(err(), "home_changed")}>
                      {" "}
                      <A href="/home-page" class={linkClass}>
                        {t("homePage.pageTitle")}
                      </A>
                    </Show>
                    <Show
                      when={
                        isError(err(), "ai_run_not_accepted") || isError(err(), "preset_outdated")
                      }
                    >
                      {" "}
                      <A href="/themes" class={linkClass}>
                        {t("experiments.form.themesLink")}
                      </A>
                    </Show>
                  </Alert>
                )}
              </Show>
              <ReadoutCard detail={d()} decide={decide()} />
              <Card labelledBy="experiment-change-h" title={t("experiments.changeTitle")}>
                <div class="flex flex-col gap-4">
                  <ChangeView
                    experiment={e()}
                    now={e().promoted_at ? undefined : (d().hero_now ?? undefined)}
                  />
                  <Show when={e().status === "draft" && comparison()}>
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
                  <Show when={stopMessage(e(), locale())}>
                    {(m) => <p class="text-sm text-foreground">{say(m())}</p>}
                  </Show>
                  <Show when={e().stop_reason !== "promoted" && e().promoted_at}>
                    {(at) => (
                      <p class="text-sm text-foreground">
                        {t("experiments.promotedOn", { date: formatDateTime(at()) })}
                      </p>
                    )}
                  </Show>
                  <Show when={can("admin") && e().change.kind === "component" && promotable(e())}>
                    <Alert tone="info">{t("experiments.actions.componentNote")}</Alert>
                  </Show>
                </div>
              </Card>
              <ConfirmDialog
                open={confirm() === "stop"}
                onOpenChange={(o) => !o && setConfirm(undefined)}
                title={t("experiments.actions.stopTitle")}
                description={t("experiments.actions.stopBody")}
                confirmLabel={t("experiments.actions.stop")}
                cancelLabel={t("common.cancel")}
                danger
                pending={action.isPending}
                onConfirm={() => action.mutate("stop")}
              />
              <ConfirmDialog
                open={confirm() === "promote" && canPromote(e())}
                onOpenChange={(o) => !o && setConfirm(undefined)}
                title={promote(e()).title}
                description={promoteQuestion(d())}
                liveDescription={e().change.kind === "home"}
                confirmLabel={reread.isError ? t("common.retry") : promote(e()).label}
                cancelLabel={t("common.cancel")}
                pending={action.isPending || reread.isPending || nextTheme.isFetching}
                onConfirm={() => (reread.isError ? reread.mutate() : action.mutate("promote"))}
              />
            </div>
          );
        }}
      </Show>
    </>
  );
}

function ChangeView(props: { experiment: Experiment; now: Schemas["HeroCopy"] | undefined }) {
  const change = () => props.experiment.change;
  const lookTokens = () => {
    const c = change();
    return c.kind === "look" ? c.tokens : undefined;
  };
  const homeContent = () => {
    const c = change();
    return c.kind === "home" ? c : undefined;
  };
  const live = useLook(() => Boolean(lookTokens()) && !props.experiment.promoted_at);
  return (
    <Show
      when={heroOf(change())}
      fallback={
        <Show
          when={lookTokens()}
          fallback={
            <Show
              when={homeContent()}
              fallback={
                <p class="text-sm text-foreground">
                  <Show
                    when={change().kind === "theme"}
                    fallback={say(changeMessage(props.experiment))}
                  >
                    <A href="/themes" class={linkClass}>
                      {say(changeMessage(props.experiment))}
                    </A>
                  </Show>
                </p>
              }
            >
              {(tested) => (
                <HomeChange tested={tested()} promoted={Boolean(props.experiment.promoted_at)} />
              )}
            </Show>
          }
        >
          {(tokens) => (
            <LookChange
              tokens={tokens()}
              live={props.experiment.promoted_at ? undefined : live.data?.tokens}
            />
          )}
        </Show>
      }
    >
      {(hero) => {
        const locales = () => [
          ...new Set(HERO_FIELDS.flatMap((f) => Object.keys(hero()[f] ?? {}))),
        ];
        return (
          <div class="flex flex-col gap-3">
            <p class="text-sm text-foreground">{say(changeMessage(props.experiment))}</p>
            <For each={locales()}>
              {(l) => (
                <section class="overflow-x-auto rounded-md border border-border">
                  <table class={tableClass} aria-label={localeName(l)}>
                    <thead>
                      <tr>
                        <Th>{localeName(l)}</Th>
                        <Show when={props.now}>
                          <Th>{t("experiments.textNow")}</Th>
                        </Show>
                        <Th>{t("experiments.textNew")}</Th>
                      </tr>
                    </thead>
                    <tbody>
                      <For each={HERO_FIELDS}>
                        {(f) => (
                          <Show when={hero()[f]?.[l]}>
                            {(text) => (
                              <tr>
                                <th
                                  scope="row"
                                  class={`${tdClass} text-left font-normal text-muted-foreground`}
                                >
                                  {t(HERO_LABEL[f])}
                                </th>
                                <Show when={props.now}>
                                  {(now) => (
                                    <td class={`${tdClass} break-words`}>{now()[f]?.[l] ?? "—"}</td>
                                  )}
                                </Show>
                                <td class={`${tdClass} font-semibold text-heading break-words`}>
                                  {text()}
                                </td>
                              </tr>
                            )}
                          </Show>
                        )}
                      </For>
                    </tbody>
                  </table>
                </section>
              )}
            </For>
          </div>
        );
      }}
    </Show>
  );
}

function ReadoutCard(props: { detail: Detail; decide: JSX.Element }) {
  const num = (n: number) => formatNumber(n, locale());
  const rate = (r: number | null | undefined) => (r == null ? "—" : formatPercent(r, locale()));
  type Arm = Schemas["Readout"]["control"];
  const undecided = () =>
    props.detail.experiment.status === "running" &&
    (props.detail.readout?.state.state ?? "collecting") === "collecting";
  const loss = (a: Arm) => perThousand(a.expected_loss, locale());
  const rows = (r: Schemas["Readout"]) =>
    (
      [
        ["assigned", (a: Arm) => num(a.assigned)],
        ["counted", (a: Arm) => num(a.subjects)],
        ["buyers", (a: Arm) => num(a.converters)],
        ["rate", (a: Arm) => rate(a.conversion_rate)],
        ["best", (a: Arm) => (a.subjects ? flooredChance(a.p_best, locale()) : "—")],
      ] as const
    ).map(([key, value]) => ({ key, values: ARMS.map((side) => value(r[side])) }));
  return (
    <Card labelledBy="experiment-readout-h" title={t("experiments.readout.title")}>
      <div class="flex flex-col gap-3">
        <p aria-live="polite" class="text-base font-semibold text-heading">
          {say(readoutMessage(props.detail, locale()))}
        </p>
        <Show when={props.detail.experiment.status === "draft"}>
          <p class="text-sm text-muted-foreground">{t("experiments.readout.draftHint")}</p>
          <EstimateNote />
        </Show>
        <Show when={!undecided()}>{props.decide}</Show>
        <Show when={props.detail.readout}>
          {(r) => (
            <>
              <p class="text-sm text-muted-foreground">
                {t("experiments.readout.asOf", { date: formatDateTime(r().as_of) })}{" "}
                {t("experiments.readout.countedHint")}
              </p>
              <Show when={props.detail.experiment.status === "running"}>
                <p class="text-sm font-semibold text-heading">
                  {t("experiments.readout.preliminary")}
                </p>
              </Show>
              <div class="overflow-hidden rounded-md border border-border">
                <table class={tableClass}>
                  <caption class="sr-only">{t("experiments.readout.caption")}</caption>
                  <thead>
                    <tr>
                      <Th srOnly>{t("experiments.readout.measure")}</Th>
                      <For each={ARMS}>
                        {(side) => <Th class="text-right">{t(`experiments.readout.${side}`)}</Th>}
                      </For>
                    </tr>
                  </thead>
                  <tbody>
                    <For each={rows(r())}>
                      {(row) => (
                        <tr>
                          <th scope="row" class={`${tdClass} text-left font-normal`}>
                            {t(`experiments.readout.columns.${row.key}`)}
                          </th>
                          <For each={row.values}>
                            {(value) => (
                              <td class={`${tdClass} figures text-right text-heading`}>{value}</td>
                            )}
                          </For>
                        </tr>
                      )}
                    </For>
                  </tbody>
                </table>
              </div>
              <Show when={promotable(props.detail.experiment) && r().variant.subjects}>
                <div class="text-sm">
                  <p class="font-semibold text-heading">
                    {t("experiments.readout.risk")}:{" "}
                    {r().variant.expected_loss < SMALLEST_SHOWN_LOSS
                      ? t("experiments.readout.riskNone")
                      : t("experiments.readout.riskValue", { loss: loss(r().variant) })}
                  </p>
                  <p class="text-muted-foreground">{t("experiments.readout.riskWhy")}</p>
                  <Collapse
                    summary={
                      <span class="font-normal text-muted-foreground">
                        {t("experiments.readout.riskHow")}
                      </span>
                    }
                  >
                    <p class="figures pb-1 text-muted-foreground">
                      {t("experiments.readout.riskMethod", {
                        control: loss(r().control),
                        variant: loss(r().variant),
                      })}
                    </p>
                  </Collapse>
                </div>
              </Show>
            </>
          )}
        </Show>
        <Show when={undecided()}>
          <section
            aria-labelledby="end-early-h"
            class="flex flex-col gap-2 border-t border-border pt-4"
          >
            <h3 id="end-early-h" class="text-sm font-semibold text-heading">
              {t("experiments.actions.endEarly")}
            </h3>
            {props.decide}
          </section>
        </Show>
      </div>
    </Card>
  );
}
