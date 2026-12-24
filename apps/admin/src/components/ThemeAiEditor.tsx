import {
  Alert,
  Badge,
  Button,
  Card,
  Collapse,
  Icon,
  linkClass,
  Spinner,
  TextField,
} from "@platform/ui";
import { A, useNavigate } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, on, Show } from "solid-js";
import { errorMessage, formatDateTime, locale, t } from "../i18n/index.ts";
import { formatNumber } from "../lib/analytics.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { designRequest, setDesignRequest } from "../lib/assistant.ts";
import { tenantKey } from "../lib/me.ts";
import {
  builtVersions,
  diffLines,
  parseReport,
  previewMark,
  RUN_ACTIVE,
  runPhase,
  runTone,
  slowPages,
} from "../lib/themes.ts";
import { QueryState } from "./Page.tsx";
import { PreviewFrame, previewLinkQuery } from "./theme/Preview.tsx";

type Run = Schemas["AiThemeRunSummary"];
type Version = Schemas["RevisionSummary"];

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
  const [prompt, setPrompt] = createSignal(initialPrompt);
  const [insightId, setInsightId] = createSignal(props.insightId);
  const [selected, setSelected] = createSignal<string>();
  const [error, setError] = createSignal<unknown>();
  let form: HTMLFormElement | undefined;
  const focusPrompt = () => requestAnimationFrame(() => form?.querySelector("textarea")?.focus());
  createEffect(() => {
    const handedOver = designRequest();
    if (!handedOver) return;
    setDesignRequest(undefined);
    setPrompt(handedOver);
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
  const earlier = () => items().filter((r) => r.id !== current());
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

  const start = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/themes/ai-runs", {
          params: { header: tenantHeader() },
          body: { prompt: prompt().trim(), insight_id: insightId() },
        }),
      ),
    onMutate: () => setError(undefined),
    onSuccess: async (r: Run) => {
      setPrompt("");
      setInsightId(undefined);
      props.onStarted();
      setSelected(r.id);
      await refresh();
    },
    onError: (e: unknown) => setError(e),
  }));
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
  const quotaExceeded = () => {
    const e = error();
    return e instanceof ApiError && e.code === "ai_quota_exceeded";
  };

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
          <form
            class="flex flex-col gap-4"
            ref={(el) => {
              form = el;
              if (initialPrompt) focusPrompt();
            }}
            onSubmit={(e) => {
              e.preventDefault();
              if (prompt().trim() && !busy()) start.mutate();
            }}
          >
            <TextField
              label={t("themes.ai.prompt")}
              description={t(busy() ? "themes.ai.waitForRun" : "themes.ai.promptHint")}
              multiline
              rows={3}
              maxLength={4000}
              value={prompt()}
              onChange={setPrompt}
              disabled={start.isPending}
            />
            <div>
              <Button
                type="submit"
                variant="confirm"
                loading={start.isPending}
                disabled={!prompt().trim() || busy()}
              >
                {t("themes.ai.start")}
              </Button>
            </div>
          </form>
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
        <Show when={!runs.data}>
          <QueryState query={runs}>{() => null}</QueryState>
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
                  versions={props.versions}
                  publish={props.publish}
                  testing={test.isPending}
                  onTest={(insight, revision) => test.mutate({ insight, revision })}
                />
              )}
            </Show>
          </div>
        </Show>
        <Show when={earlier().length}>
          <Collapse summary={t("themes.ai.earlier", { count: earlier().length })}>
            <ul class="-ml-5 divide-y divide-border rounded-md border border-border">
              <For each={earlier()}>
                {(r) => (
                  <li class="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 px-3 py-2 text-sm">
                    <button
                      type="button"
                      class="line-clamp-2 min-w-48 flex-1 rounded-sm text-left font-semibold text-heading wrap-anywhere hover:text-accent-700 hover:underline"
                      onClick={() => setSelected(r.id)}
                    >
                      {r.prompt}
                    </button>
                    <span class="flex items-center gap-3">
                      <Badge tone={runTone(r.status)}>
                        {t(`themes.ai.statuses.${r.status as "queued"}`)}
                      </Badge>
                      <span class="figures text-xs text-muted-foreground">
                        {formatDateTime(r.created_at)}
                      </span>
                    </span>
                  </li>
                )}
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
  versions: readonly Version[];
  publish: (id: string) => (() => void) | undefined;
  testing: boolean;
  onTest: (insightId: string, versionId: string) => void;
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
  const built = () => (run().status === "discarded" ? [] : builtVersions(run(), props.versions));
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
              <p class="text-sm text-muted-foreground">{t("themes.ai.acceptHint")}</p>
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
      <PreviewFrame title={title()} url={props.url} />
      <p class="text-sm text-muted-foreground">{t("themes.previewHint")}</p>
    </section>
  );
}
