import {
  Alert,
  Badge,
  Button,
  Card,
  Collapse,
  describedBy,
  FileInput,
  FormGroup,
  Icon,
  linkClass,
  Spinner,
  TextField,
} from "@platform/ui";
import { A, useNavigate } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import {
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  For,
  Index,
  on,
  type Setter,
  Show,
} from "solid-js";
import { errorMessage, formatDateTime, locale, t } from "../i18n/index.ts";
import { formatNumber } from "../lib/analytics.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { designRequest, setDesignRequest } from "../lib/assistant.ts";
import { tenantKey } from "../lib/me.ts";
import {
  builtVersions,
  chainSteps,
  diffLines,
  otherDesigns,
  parseReport,
  previewMark,
  RUN_ACTIVE,
  runPhase,
  runTone,
  slowPages,
  startedFrom,
} from "../lib/themes.ts";
import { ACCEPTED_TYPES, checkFile } from "../lib/upload.ts";
import { QueryState } from "./Page.tsx";
import { PreviewFrame, previewLinkQuery } from "./theme/Preview.tsx";

type Run = Schemas["AiThemeRunSummary"];
type Version = Schemas["RevisionSummary"];
type NewRun = Schemas["AiThemeNewRun"];
type Picture = Schemas["AiThemeRequestPicture"];
interface Draft {
  prompt: string;
  pictures: Picture[];
}

const MAX_PICTURES = 3;
const emptyDraft = (prompt = ""): Draft => ({ prompt, pictures: [] });
const DAY_MS = 86_400_000;

const unsettled = (r: Run) =>
  RUN_ACTIVE.has(r.status) ||
  r.status === "succeeded" ||
  ((r.status === "failed" || r.status === "unchanged") &&
    Date.now() - Date.parse(r.updated_at) < DAY_MS);

const lineClass = {
  file: "font-semibold text-heading",
  hunk: "text-muted-foreground",
  add: "bg-success-50 text-success-700",
  del: "bg-error-50 text-error-700",
  ctx: "text-foreground",
} as const;

/** A unified diff, coloured per line (plain text only). */
export function DiffView(props: { diff: string; label: string }) {
  const lines = createMemo(() => diffLines(props.diff));
  return (
    // A scrollable region: focusable so keyboard users can scroll it.
    <section
      aria-label={props.label}
      // biome-ignore lint/a11y/noNoninteractiveTabindex: the scrollable region must be reachable by keyboard
      tabIndex={0}
      class="max-h-[32rem] overflow-auto rounded-md border border-border bg-background p-2"
    >
      <pre class="font-mono text-xs leading-5">
        <For each={lines()}>
          {(l) => (
            <div class={`${lineClass[l.kind]} whitespace-pre-wrap break-all`}>{l.text || " "}</div>
          )}
        </For>
      </pre>
    </section>
  );
}

export function VersionChanges(props: { id: string }) {
  const [open, setOpen] = createSignal(false);
  const diff = createQuery(() => ({
    queryKey: tenantKey("theme-revision-diff", props.id),
    enabled: open(),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/themes/revisions/{id}/diff", {
          params: { header: tenantHeader(), path: { id: props.id } },
        }),
      ),
  }));
  return (
    <Collapse class="text-sm" summary={t("themes.ai.showChanges")} onToggle={setOpen}>
      <Show when={open()}>
        <QueryState query={diff}>
          {(d) => (
            <Show
              when={d.diff}
              fallback={<p class="text-muted-foreground">{t("themes.ai.noDiff")}</p>}
            >
              <DiffView diff={d.diff} label={t("themes.ai.diff")} />
            </Show>
          )}
        </QueryState>
      </Show>
    </Collapse>
  );
}

function RequestForm(props: {
  label: string;
  hint: string;
  submit: string;
  main?: boolean;
  draft: Draft;
  setDraft: Setter<Draft>;
  origin: Pick<NewRun, "insight_id" | "continues_run_id">;
  busy: boolean;
  onStarted: (run: Run) => void;
  ref?: (el: HTMLFormElement) => void;
}) {
  const fileId = createUniqueId();
  const picker = () => document.getElementById(fileId);
  let list: HTMLUListElement | undefined;
  const pictures = () => props.draft.pictures;
  const setPictures = (change: (all: Picture[]) => Picture[]) =>
    props.setDraft((d) => ({ ...d, pictures: change(d.pictures) }));
  const [error, setError] = createSignal<unknown>();
  const [refused, setRefused] = createSignal<string>();
  const start = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/themes/ai-runs", {
          params: { header: tenantHeader() },
          body: {
            prompt: props.draft.prompt.trim(),
            pictures: pictures().length ? pictures() : undefined,
            ...props.origin,
          },
        }),
      ),
    onMutate: () => setError(undefined),
    onSuccess: (r: Run) => {
      props.setDraft(emptyDraft());
      props.onStarted(r);
    },
    onError: (e: unknown) => setError(e),
  }));
  const upload = createMutation(() => ({
    mutationFn: async (file: File) => {
      const { id } = await unwrap(
        api.POST("/admin/v1/themes/ai-pictures", {
          params: { header: tenantHeader() },
          body: [],
          bodySerializer: () => file,
          headers: { "Content-Type": "application/octet-stream" },
        }),
      );
      return { id, name: file.name };
    },
    onSuccess: (p: Picture) => {
      const waiting = document.activeElement === picker();
      setPictures((all) => [...all, p]);
      if (waiting) (picker() ?? list)?.focus();
    },
    onError: (e: unknown) => setRefused(errorMessage(e)),
  }));
  const add = (file: File | undefined) => {
    setRefused(undefined);
    if (!file || upload.isPending) return;
    const check = checkFile(file);
    if (check === "ok") upload.mutate(file);
    else setRefused(t(`errors.${check}`));
  };
  const quotaExceeded = () => {
    const e = error();
    return e instanceof ApiError && e.code === "ai_quota_exceeded";
  };
  const ready = () => Boolean(props.draft.prompt.trim()) && !props.busy && !upload.isPending;
  return (
    <form
      class="flex flex-col gap-4"
      ref={(el) => props.ref?.(el)}
      onSubmit={(e) => {
        e.preventDefault();
        if (ready() && !start.isPending) start.mutate();
      }}
    >
      <TextField
        label={props.label}
        description={props.hint}
        multiline
        rows={3}
        maxLength={4000}
        value={props.draft.prompt}
        onChange={(prompt) => props.setDraft((d) => ({ ...d, prompt }))}
        disabled={start.isPending}
      />
      <FormGroup
        for={fileId}
        label={t("themes.ai.pictures")}
        description={t("themes.ai.picturesHint")}
      >
        <div class="flex flex-col gap-2">
          <Show when={pictures().length}>
            <ul
              tabIndex={-1}
              ref={(el) => {
                list = el;
              }}
              class="flex flex-col gap-1 rounded-sm text-sm"
            >
              <For each={pictures()}>
                {(p) => (
                  <li class="flex items-center gap-2">
                    <span class="min-w-0 truncate">{p.name}</span>
                    <Button
                      category="tertiary"
                      size="small"
                      iconOnly
                      icon="close"
                      aria-label={t("themes.ai.removePicture", { name: p.name })}
                      disabled={start.isPending}
                      onClick={() => {
                        setPictures((all) => all.filter((o) => o.id !== p.id));
                        picker()?.focus();
                      }}
                    />
                  </li>
                )}
              </For>
            </ul>
          </Show>
          <Show when={pictures().length < MAX_PICTURES}>
            <FileInput
              id={fileId}
              aria-describedby={describedBy(fileId, { description: t("themes.ai.picturesHint") })}
              accept={ACCEPTED_TYPES.join(",")}
              chooseLabel={t("themes.ai.addPicture")}
              emptyLabel={upload.isPending ? t("themes.ai.uploading") : ""}
              disabled={start.isPending}
              aria-disabled={upload.isPending}
              onClick={(e) => {
                if (upload.isPending) e.preventDefault();
              }}
              onChange={add}
              reset
            />
          </Show>
        </div>
      </FormGroup>
      <Show when={refused()}>
        <Alert tone="error">{refused()}</Alert>
      </Show>
      <Show when={error()}>
        <Alert tone="error">
          <Show when={quotaExceeded()} fallback={errorMessage(error())}>
            {t("ai.quotaExceeded")}{" "}
            <A href="/settings/ai" class={linkClass}>
              {t("ai.seeUsage")}
            </A>
          </Show>
        </Alert>
      </Show>
      <div>
        <Button
          type="submit"
          variant={props.main ? "confirm" : "default"}
          loading={start.isPending}
          disabled={!ready()}
        >
          {props.submit}
        </Button>
      </div>
    </form>
  );
}

const stepNote = ({ run, branchedFrom }: ReturnType<typeof chainSteps<Run>>[number]) =>
  [
    branchedFrom && t("themes.ai.fromStep", { number: branchedFrom }),
    run.pictures.length && t("themes.ai.picturesOf", { names: run.pictures.join(", ") }),
  ]
    .filter(Boolean)
    .join(" · ");

function RunRow(props: {
  run: Run;
  number?: number;
  note?: string;
  current?: boolean;
  onSelect: () => void;
}) {
  return (
    <li class="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 px-3 py-2 text-sm">
      <div class="min-w-48 flex-1">
        <button
          type="button"
          aria-current={props.current ? "step" : undefined}
          class="line-clamp-2 rounded-sm text-left text-heading wrap-anywhere hover:text-accent-700 hover:underline"
          classList={{ "font-semibold": props.current !== false }}
          onClick={() => props.onSelect()}
        >
          <Show when={props.number}>{props.number}. </Show>
          {props.run.prompt}
        </button>
        <Show when={props.note}>
          <p class="text-xs text-muted-foreground wrap-anywhere">{props.note}</p>
        </Show>
      </div>
      <span class="flex items-center gap-3">
        <Badge tone={runTone(props.run.status)}>
          {t(`themes.ai.statuses.${props.run.status as "queued"}`)}
        </Badge>
        <span class="figures text-xs text-muted-foreground">
          {formatDateTime(props.run.created_at)}
        </span>
      </span>
    </li>
  );
}

export function ThemeAiEditor(props: {
  canEdit: boolean;
  versions: readonly Version[];
  publish: (id: string) => (() => void) | undefined;
  initialPrompt?: string;
  insightId?: string;
  onStarted: () => void;
}) {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const initialPrompt = props.initialPrompt ?? "";
  const [draft, setDraft] = createSignal(emptyDraft(initialPrompt));
  const [next, setNext] = createSignal(emptyDraft());
  const [insightId, setInsightId] = createSignal(props.insightId);
  const [selected, setSelected] = createSignal<string>();
  const [error, setError] = createSignal<unknown>();
  let form: HTMLFormElement | undefined;
  const focusPrompt = () => requestAnimationFrame(() => form?.querySelector("textarea")?.focus());
  createEffect(() => {
    const handedOver = designRequest();
    if (!handedOver) return;
    setDesignRequest(undefined);
    setDraft((d) => ({ ...d, prompt: handedOver }));
    setInsightId(undefined);
    focusPrompt();
  });

  const runs = createQuery(() => ({
    queryKey: tenantKey("theme-ai-runs"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/themes/ai-runs", { params: { header: tenantHeader() } })),
    refetchInterval: (q: { state: { data?: { items: Run[] } } }) =>
      q.state.data?.items.some((r) => RUN_ACTIVE.has(r.status)) ? 3000 : false,
  }));
  const items = () => runs.data?.items ?? [];
  const current = () => selected() ?? items().slice(0, 1).find(unsettled)?.id;
  const chain = () => items().find((r) => r.id === current())?.chain_id;
  const steps = createMemo(() => chainSteps(items(), chain()));
  const earlier = () => otherDesigns(items(), chain());
  let stepsHeading: HTMLHeadingElement | undefined;
  const detail = createQuery(() => ({
    queryKey: tenantKey("theme-ai-run", current()),
    enabled: Boolean(current()),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/themes/ai-runs/{id}", {
          params: { header: tenantHeader(), path: { id: current() ?? "" } },
        }),
      ),
    refetchInterval: (q: { state: { data?: Schemas["AiThemeRunDetail"] } }) =>
      RUN_ACTIVE.has(q.state.data?.run.status ?? "") ? 2000 : false,
  }));
  const busy = () => items().some((r) => RUN_ACTIVE.has(r.status));
  const runProgress = () => [detail.data?.run.checks_run, detail.data?.run.status];
  const reloadVersions = () =>
    void qc.invalidateQueries({ queryKey: tenantKey("theme-revisions") });
  createEffect(on(runProgress, reloadVersions, { defer: true }));
  const refresh = async () => {
    await qc.invalidateQueries({ queryKey: tenantKey("theme-ai-runs") });
    await qc.invalidateQueries({ queryKey: tenantKey("theme-ai-run") });
    await qc.invalidateQueries({ queryKey: tenantKey("theme-revisions") });
  };

  const show = async (r: Run) => {
    await refresh();
    setSelected(r.id);
  };
  const act = createMutation(() => ({
    mutationFn: (v: { id: string; action: "cancel" | "accept" | "discard" }) => {
      const opts = { params: { header: tenantHeader(), path: { id: v.id } } };
      if (v.action === "cancel")
        return unwrap(api.POST("/admin/v1/themes/ai-runs/{id}/cancel", opts));
      if (v.action === "accept")
        return unwrap(api.POST("/admin/v1/themes/ai-runs/{id}/accept", opts));
      return unwrap(api.POST("/admin/v1/themes/ai-runs/{id}/discard", opts));
    },
    onMutate: (v) => {
      setError(undefined);
      setSelected(v.id);
    },
    onSuccess: refresh,
    onError: (e: unknown) => setError(e),
  }));
  const test = createMutation(() => ({
    mutationFn: (v: { insight: string; revision: string }) =>
      unwrap(
        api.POST("/admin/v1/insights/{id}/experiments", {
          params: { header: tenantHeader(), path: { id: v.insight } },
          body: { revision_id: v.revision },
        }),
      ),
    onMutate: () => setError(undefined),
    onSuccess: async (e: Schemas["Experiment"]) => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: tenantKey("insights") }),
        qc.invalidateQueries({ queryKey: tenantKey("experiments") }),
      ]);
      navigate(`/experiments/${e.id}`);
    },
    onError: (e: unknown) => setError(e),
  }));
  return (
    <Card
      labelledBy="ai-edit-h"
      title={
        <span class="flex flex-wrap items-center gap-2">
          {t("themes.ai.title")}
          <Show when={runs.data?.provider === "fake"}>
            <Badge tone="info">{t("ai.demo")}</Badge>
          </Show>
        </span>
      }
      description={t("themes.ai.hint")}
    >
      <div class="flex flex-col gap-4">
        <Show when={props.canEdit && runs.data?.provider !== "disabled"}>
          <RequestForm
            main
            label={t("themes.ai.prompt")}
            hint={t(busy() ? "themes.ai.waitForRun" : "themes.ai.promptHint")}
            submit={t("themes.ai.start")}
            draft={draft()}
            setDraft={setDraft}
            origin={{ insight_id: insightId() }}
            busy={busy()}
            onStarted={(r) => {
              setInsightId(undefined);
              props.onStarted();
              void show(r);
            }}
            ref={(el) => {
              form = el;
              if (initialPrompt) focusPrompt();
            }}
          />
        </Show>
        <Show when={error()}>
          <Alert tone="error">{errorMessage(error())}</Alert>
        </Show>
        <Show when={!runs.data}>
          <QueryState query={runs}>{() => null}</QueryState>
        </Show>
        <Show when={steps().length > 1}>
          <section aria-labelledby="ai-steps-h">
            <h3
              id="ai-steps-h"
              tabIndex={-1}
              ref={(el) => {
                stepsHeading = el;
              }}
              class="text-base font-semibold text-heading"
            >
              {t("themes.ai.chain")}
            </h3>
            <p class="mb-2 text-sm text-muted-foreground">{t("themes.ai.chainHint")}</p>
            <ol class="divide-y divide-border rounded-md border border-border">
              <Index each={steps()}>
                {(s) => (
                  <RunRow
                    run={s().run}
                    number={s().number}
                    current={s().run.id === current()}
                    note={stepNote(s())}
                    onSelect={() => setSelected(s().run.id)}
                  />
                )}
              </Index>
            </ol>
          </section>
        </Show>
        <Show when={current()}>
          <div class="rounded-md border border-border p-4">
            <Show
              when={detail.data}
              fallback={<QueryState query={detail}>{() => null}</QueryState>}
            >
              {(d) => (
                <RunView
                  detail={d()}
                  canEdit={props.canEdit}
                  pending={act.isPending}
                  onAction={(action) => act.mutate({ id: d().run.id, action })}
                  steps={steps()}
                  versions={props.versions}
                  publish={props.publish}
                  testing={test.isPending}
                  onTest={(insight, revision) => test.mutate({ insight, revision })}
                  canContinue={props.canEdit && runs.data?.provider !== "disabled" && !busy()}
                  next={next()}
                  setNext={setNext}
                  onContinued={(r) =>
                    void show(r).then(() => requestAnimationFrame(() => stepsHeading?.focus()))
                  }
                />
              )}
            </Show>
          </div>
        </Show>
        <Show when={earlier().length}>
          <Collapse summary={t("themes.ai.earlier", { count: earlier().length })}>
            <ul class="-ml-5 divide-y divide-border rounded-md border border-border">
              <For each={earlier()}>
                {(r) => <RunRow run={r} onSelect={() => setSelected(r.id)} />}
              </For>
            </ul>
          </Collapse>
        </Show>
      </div>
    </Card>
  );
}

function RunView(props: {
  detail: Schemas["AiThemeRunDetail"];
  canEdit: boolean;
  pending: boolean;
  onAction: (a: "cancel" | "accept" | "discard") => void;
  steps: ReturnType<typeof chainSteps<Run>>;
  versions: readonly Version[];
  publish: (id: string) => (() => void) | undefined;
  testing: boolean;
  onTest: (insightId: string, versionId: string) => void;
  canContinue: boolean;
  next: Draft;
  setNext: Setter<Draft>;
  onContinued: (run: Run) => void;
}) {
  const run = () => props.detail.run;
  const report = createMemo(() => parseReport(props.detail.report ?? {}));
  const active = () => RUN_ACTIVE.has(run().status);
  const version = () => {
    const { revision_id: id, revision_number: number } = run();
    return id && number ? { id, number } : undefined;
  };
  const progress = createMemo(() =>
    active()
      ? t(`themes.ai.phases.${runPhase(run(), props.detail.steps, props.versions)}`)
      : t(`themes.ai.statuses.${run().status as "queued"}`),
  );
  const own = () => builtVersions(run(), props.versions);
  const borrowed = () =>
    active() || own().length ? undefined : startedFrom(run(), props.steps, props.versions);
  const built = () => {
    const from = borrowed();
    return from ? [from.version] : own();
  };
  const link = createQuery(() => ({
    ...previewLinkQuery(built()[0]?.id),
    placeholderData: (previous: { id: string | undefined; url: string } | undefined) => previous,
  }));
  const shown = () => {
    const version = built().find((v) => v.id === link.data?.id);
    return version && link.data ? { version, url: link.data.url } : undefined;
  };
  const acceptable = () => {
    const version = shown()?.version;
    return (
      version &&
      version.id === run().revision_id &&
      previewMark(version.status, run().status) === "passed"
    );
  };
  return (
    <article aria-labelledby="ai-run-h" class="flex flex-col gap-4">
      <h3
        id="ai-run-h"
        class="flex flex-wrap items-center gap-2 text-base font-semibold text-heading"
      >
        <span class="wrap-anywhere">{run().prompt}</span>
        <Badge tone={runTone(run().status)}>
          {t(`themes.ai.statuses.${run().status as "queued"}`)}
        </Badge>
      </h3>
      <div
        class="grid gap-4"
        classList={{ "@4xl:grid-cols-[minmax(0,2fr)_minmax(0,5fr)] @4xl:gap-6": Boolean(shown()) }}
      >
        <div class="flex min-w-0 flex-col gap-4">
          <div class="text-sm">
            <p role="status" class="flex items-start gap-2" classList={{ "sr-only": !active() }}>
              <Show when={active()}>
                <span class="mt-1">
                  <Spinner size="sm" />
                </span>
              </Show>
              {progress()}
            </p>
            <Show when={active()}>
              <p class="mt-1 text-muted-foreground">{t("themes.ai.working")}</p>
              <p class="figures mt-1 text-xs text-muted-foreground">
                {t("themes.ai.progress", {
                  turns: run().turns,
                  maxTurns: props.detail.limits.max_turns,
                  checks: run().checks_run,
                  maxChecks: props.detail.limits.max_checks,
                })}
              </p>
            </Show>
          </div>
          <Show when={run().error}>
            <Alert tone="error">{run().error}</Alert>
          </Show>
          <Show when={props.detail.summary}>
            <div>
              <h4 class="mb-1 text-sm font-semibold text-heading">
                {t(run().status === "unchanged" ? "themes.ai.whyUnchanged" : "themes.ai.summary")}
              </h4>
              <p class="text-sm whitespace-pre-wrap break-words">{props.detail.summary}</p>
            </div>
          </Show>
          <Show when={props.detail.report}>
            <Show
              when={report().failures.length}
              fallback={
                <Show when={run().status === "succeeded" || run().status === "accepted"}>
                  <p class="flex items-center gap-1.5 text-sm text-success-700">
                    <Icon name="check-circle" class="text-success-600" />
                    {t("themes.ai.checksPassed", { number: run().revision_number ?? 0 })}
                  </p>
                </Show>
              }
            >
              <div>
                <h4 class="mb-1 text-sm font-semibold text-heading">{t("themes.ai.checks")}</h4>
                <ul class="list-disc pl-5 text-sm text-error-700">
                  <For each={report().failures}>
                    {(f) => <li class="break-words whitespace-pre-wrap">{f}</li>}
                  </For>
                </ul>
              </div>
            </Show>
          </Show>
          <Show when={slowPages(report()).length}>
            <div>
              <h4 class="mb-1 text-sm font-semibold text-heading">{t("themes.ai.slow.title")}</h4>
              <p class="text-sm text-muted-foreground">{t("themes.ai.slow.hint")}</p>
              <ul class="mt-1 list-disc pl-5 text-sm">
                <For each={slowPages(report())}>
                  {(p) => (
                    <li>
                      {t(`themes.ai.slow.${p.kind as "home"}`, {
                        seconds: formatNumber(p.seconds, locale()),
                        target: formatNumber(p.target, locale()),
                      })}
                    </li>
                  )}
                </For>
              </ul>
            </div>
          </Show>
          <Show when={run().status === "accepted" && version()}>
            {(v) => (
              <Alert
                live
                tone="success"
                actions={
                  <>
                    <Show when={props.canEdit && run().insight_id}>
                      {(insight) => (
                        <Button
                          loading={props.testing}
                          onClick={() => props.onTest(insight(), v().id)}
                        >
                          {t("themes.ai.testIt")}
                        </Button>
                      )}
                    </Show>
                    <Show when={props.publish(v().id)}>
                      {(publish) => (
                        <Button variant="confirm" onClick={() => publish()()}>
                          {t("themes.publish")}
                        </Button>
                      )}
                    </Show>
                  </>
                }
              >
                {t("themes.ai.accepted", { number: v().number })}
              </Alert>
            )}
          </Show>
          <Show when={run().status === "cancelled"}>
            <p class="text-sm text-muted-foreground">{t("themes.ai.stopped")}</p>
          </Show>
          <Show when={run().status === "discarded"}>
            <p class="text-sm text-muted-foreground">{t("themes.ai.discarded")}</p>
          </Show>
          <Show when={props.canEdit && active() && !run().cancel_requested}>
            <div>
              <Button loading={props.pending} onClick={() => props.onAction("cancel")}>
                {t("themes.ai.cancel")}
              </Button>
            </div>
          </Show>
          <Show when={props.canEdit && run().status === "succeeded"}>
            <div class="flex flex-col gap-3 border-t border-border pt-4">
              <p class="text-sm text-muted-foreground">
                {t("themes.ai.acceptHint")}
                <Show when={run().continues_run_id}> {t("themes.ai.acceptChain")}</Show>
              </p>
              <div class="flex flex-wrap gap-2">
                <Show when={acceptable()}>
                  <Button
                    variant="confirm"
                    loading={props.pending}
                    onClick={() => props.onAction("accept")}
                  >
                    {t("themes.ai.accept")}
                  </Button>
                </Show>
                <Button
                  category="tertiary"
                  disabled={props.pending}
                  onClick={() => props.onAction("discard")}
                >
                  {t("themes.ai.discard")}
                </Button>
              </div>
            </div>
          </Show>
          <Show when={props.canContinue && !active()}>
            <div class="border-t border-border pt-4">
              <RequestForm
                label={t("themes.ai.next")}
                hint={t("themes.ai.nextHint")}
                submit={t("themes.ai.continue")}
                draft={props.next}
                setDraft={props.setNext}
                origin={{ continues_run_id: run().id }}
                busy={false}
                onStarted={props.onContinued}
              />
            </div>
          </Show>
        </div>
        <Show when={link.isError}>
          <Alert tone="error">{errorMessage(link.error)}</Alert>
        </Show>
        <Show when={shown()}>
          {(s) => (
            <RunPreview
              version={s().version}
              url={s().url}
              mark={previewMark(s().version.status, run().status)}
              step={borrowed()?.number}
            />
          )}
        </Show>
      </div>
      <Collapse summary={t("themes.ai.details")}>
        <div class="-ml-5 flex flex-col gap-4">
          <div>
            <h4 class="mb-2 text-sm font-semibold text-heading">{t("themes.ai.steps")}</h4>
            <Show
              when={props.detail.steps.length}
              fallback={<p class="text-sm text-muted-foreground">{t("themes.ai.noSteps")}</p>}
            >
              <ol class="flex flex-col gap-1.5 text-sm">
                <For each={props.detail.steps}>
                  {(s) => (
                    <li class="flex flex-wrap items-baseline gap-2">
                      <Badge tone={s.ok ? "neutral" : "error"}>
                        {t(`themes.ai.tools.${s.tool as "read_file"}`)}
                      </Badge>
                      <Show when={s.path}>
                        <code class="font-mono text-xs break-all">{s.path}</code>
                      </Show>
                      <Show when={!s.ok || s.tool === "run_checks"}>
                        <span
                          class="text-xs break-all"
                          classList={{ "text-error-700": !s.ok, "text-muted-foreground": s.ok }}
                        >
                          {s.detail}
                        </span>
                      </Show>
                    </li>
                  )}
                </For>
              </ol>
            </Show>
          </div>
          <Show when={props.detail.diff}>
            {(diff) => (
              <div>
                <h4 class="mb-2 text-sm font-semibold text-heading">{t("themes.ai.diff")}</h4>
                <DiffView diff={diff()} label={t("themes.ai.diff")} />
              </div>
            )}
          </Show>
          <p class="figures text-xs text-muted-foreground">
            {t("themes.ai.usage", { tokens: formatNumber(run().tokens, locale()) })}
          </p>
        </div>
      </Collapse>
    </article>
  );
}

const markTone = { running: "info", passed: "success", failed: "error" } as const;

function RunPreview(props: {
  version: Version;
  url: string;
  mark: ReturnType<typeof previewMark>;
  step: number | undefined;
}) {
  const title = () => t("themes.previewOf", { number: props.version.number });
  return (
    <section aria-labelledby="ai-preview-h" class="flex min-w-0 flex-col gap-3">
      <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <div class="flex flex-wrap items-center gap-2">
          <h4 id="ai-preview-h" class="font-semibold text-heading">
            {title()}
          </h4>
          <Badge tone={markTone[props.mark]}>{t(`themes.ai.marks.${props.mark}`)}</Badge>
        </div>
        <a
          class={`inline-flex items-center gap-1 text-sm ${linkClass}`}
          href={props.url}
          target="_blank"
          rel="noopener noreferrer"
        >
          {t("themes.openTab")}
          <Icon name="external-link" />
        </a>
      </div>
      <Show when={props.step}>
        {(number) => <p class="text-sm">{t("themes.ai.versionOfStep", { number: number() })}</p>}
      </Show>
      <PreviewFrame title={title()} url={props.url} />
      <p class="text-sm text-muted-foreground">{t("themes.previewHint")}</p>
    </section>
  );
}
