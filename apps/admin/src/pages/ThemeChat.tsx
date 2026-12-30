import { Alert, Badge, Button, linkClass, SegmentedControl, showToast } from "@platform/ui";
import { A, useLocation, useNavigate } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  type JSX,
  Match,
  Show,
  Switch,
} from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { type Draft, emptyDraft, startRun, WorkingNote } from "../components/ThemeAiEditor.tsx";
import { Composer } from "../components/theme/chat/Composer.tsx";
import { type Shown, Stage } from "../components/theme/chat/Stage.tsx";
import {
  DirectMessage,
  Hello,
  Log,
  Pending,
  type Run,
  RunMessage,
  useRun,
  type Version,
} from "../components/theme/chat/Thread.tsx";
import { useDirectChange } from "../components/theme/DirectChange.tsx";
import { previewLinkQuery } from "../components/theme/Preview.tsx";
import { PublishDialog } from "../components/theme/PublishDialog.tsx";
import { errorMessage, formatDateTime, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, tenantId, unwrap } from "../lib/api.ts";
import { designRequest, setDesignRequest } from "../lib/assistant.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useThemeAiRuns, useThemeVersions } from "../lib/queries.ts";
import { conversation, type Problem } from "../lib/theme-chat.ts";
import {
  builtVersions,
  chainSteps,
  otherDesigns,
  previewMark,
  previousVersion,
  RUN_ACTIVE,
  runPhase,
  startedFrom,
} from "../lib/themes.ts";

const DAY_MS = 86_400_000;

function unfinished(run: Run, version: Version | undefined): boolean {
  if (RUN_ACTIVE.has(run.status) || run.status === "succeeded") return true;
  if (run.status === "accepted") return version?.status === "ready";
  return (
    ["failed", "unchanged"].includes(run.status) && Date.now() - Date.parse(run.updated_at) < DAY_MS
  );
}

export default function ThemeChat() {
  const { can } = useMembership();
  const list = useThemeVersions();
  return (
    <>
      <PageHeader
        back={{ href: "/themes", label: t("themes.title") }}
        title={t("themes.chat.title")}
      />
      <Show when={!can("admin")}>
        <Alert tone="info" class="mb-4 max-w-2xl">
          {t("emails.adminOnly")}
        </Alert>
      </Show>
      <Show when={list.data} fallback={<QueryState query={list}>{() => null}</QueryState>}>
        {(all) => <Workspace versions={all().items} canEdit={can("admin")} />}
      </Show>
    </>
  );
}

function Workspace(props: { versions: readonly Version[]; canEdit: boolean }) {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const location = useLocation<{ aiPrompt?: unknown; insightId?: unknown; separate?: unknown }>();
  const direct = useDirectChange();
  const runs = useThemeAiRuns();
  const { presence } = direct;

  const asked = location.state;
  const [insight, setInsight] = createSignal(
    typeof asked?.insightId === "string" ? asked.insightId : undefined,
  );
  const [draft, setDraft] = createSignal<Draft>(
    emptyDraft(typeof asked?.aiPrompt === "string" ? asked.aiPrompt : ""),
  );
  const [picked, setPicked] = createSignal<string | null | undefined>(
    insight() || asked?.separate === true ? null : undefined,
  );
  const [view, setView] = createSignal<"chat" | "preview">("chat");
  const [listing, setListing] = createSignal(false);
  const [error, setError] = createSignal<unknown>();
  const [publishing, setPublishing] = createSignal<{ version: Version; accept?: string }>();
  let form: HTMLFormElement | undefined;
  const focusComposer = () =>
    requestAnimationFrame(() => {
      const box = form?.querySelector("textarea");
      box?.focus();
      box?.setSelectionRange(box.value.length, box.value.length);
    });
  createEffect(() => {
    const handedOver = designRequest();
    if (!handedOver) return;
    setDesignRequest(undefined);
    setDraft((d) => ({ ...d, prompt: handedOver }));
    setInsight(undefined);
    focusComposer();
  });

  const versionOf = (run: Run | undefined) => props.versions.find((v) => v.id === run?.revision_id);
  const live = createMemo(() => props.versions.find((v) => v.active));
  const items = createMemo(() => (runs.data?.items ?? []).filter((r) => !r.test_goal));
  const newest = () => items().find((run, i) => i === 0 && unfinished(run, versionOf(run)));
  createEffect(() => {
    if (picked() === undefined) setPicked(newest()?.id);
  });
  const tip = createMemo(() =>
    picked() === undefined ? newest() : items().find((r) => r.id === picked()),
  );
  const detail = useRun(() => tip()?.id);
  const steps = createMemo(() => chainSteps(items(), tip()?.chain_id));
  const [said, setSaid] = createSignal<readonly (string | undefined)[]>([]);
  const thread = createMemo(() =>
    [...new Set([...said(), tip()?.chain_id])].flatMap((chain) => chainSteps(items(), chain)),
  );
  const working = () => runs.data?.items.find((r) => RUN_ACTIVE.has(r.status));
  const elsewhere = () => {
    const run = working();
    return run && !thread().some((s) => s.run.id === run.id) ? run : undefined;
  };
  const active = () => RUN_ACTIVE.has(tip()?.status ?? "");
  const inShop = () => {
    const now = live();
    return Boolean(now && tip()?.status === "accepted" && tip()?.revision_id === now.id);
  };

  const progress = () => items().map((r) => `${r.id} ${r.status} ${r.revision_id}`);
  createEffect((before: string | undefined) => {
    const now = progress().join();
    if (before && before !== now)
      for (const key of ["theme-revisions", "ai-usage"])
        void qc.invalidateQueries({ queryKey: tenantKey(key) });
    return now;
  });
  const refresh = () =>
    Promise.all(
      ["theme-ai-runs", "theme-ai-run", "theme-revisions", "ai-usage"].map((key) =>
        qc.invalidateQueries({ queryKey: tenantKey(key) }),
      ),
    );

  const own = () => {
    const run = tip();
    return run ? builtVersions(run, props.versions) : [];
  };
  const borrowed = () => (own().length ? undefined : startedFrom(tip(), steps(), props.versions));
  const built = () => own()[0] ?? borrowed()?.version;
  const link = createQuery(() => ({
    ...previewLinkQuery(built()?.id),
    placeholderData: (previous: { id: string | undefined; url: string } | undefined) => previous,
  }));
  const liveLink = createQuery(() =>
    previewLinkQuery(live()?.artifact_id ? live()?.id : undefined),
  );
  const seen = () => {
    const id = link.data?.id;
    return [...own(), borrowed()?.version].find((v) => v && v.id === id && v.id !== live()?.id);
  };
  const changed = (): Shown | undefined => {
    const version = seen();
    const from = borrowed();
    if (!version || !link.data) return undefined;
    return {
      url: link.data.url,
      mark: from ? undefined : previewMark(version.status, tip()?.status ?? ""),
      note: from && !active() ? t("themes.ai.versionOfStep", { number: from.number }) : undefined,
    };
  };

  const goesOnFrom = () => (inShop() ? undefined : tip());
  const earlierWish = () => {
    const from = goesOnFrom();
    if (!from || thread().at(-1)?.run.id === from.id) return undefined;
    return steps().find((s) => s.run.id === from.id)?.number;
  };
  const started = async (
    run: Run,
    from: Run | undefined,
    here: () => boolean,
    waiting: "dropped" | "joined" = "joined",
  ) => {
    if (here()) direct.drop(waiting);
    await refresh();
    if (!here()) return;
    setInsight(undefined);
    if (location.state) navigate("/themes/edit", { replace: true, scroll: false });
    setSaid((all) => [...all, (from ?? tip())?.chain_id, run.chain_id]);
    setPicked(run.id);
  };
  let sorting: Draft | undefined;
  const sort = (wish: Draft) => {
    sorting = wish;
    return direct.ask(wish.prompt).finally(() => {
      if (sorting === wish) sorting = undefined;
    });
  };
  const send = createMutation(() => ({
    mutationFn: async ({ again, ...wish }: Draft & { again?: Run }) => {
      const here = presence();
      const from = again ?? goesOnFrom();
      const simple = !wish.pictures.length && !insight() && !from;
      if (simple && (await sort(wish)) !== "needs_edit") return;
      if (!here()) return;
      const waiting = again ? undefined : direct.proposed();
      const run = await startRun({
        prompt: [...(waiting?.wishes ?? []), wish.prompt].join("\n"),
        pictures: wish.pictures.length ? wish.pictures : undefined,
        continues_run_id: from?.id,
        insight_id: from ? undefined : insight(),
      });
      await started(run, from, here, again ? "dropped" : "joined");
    },
    onMutate: ({ again }: Draft & { again?: Run }) => {
      setError(undefined);
      if (!again) setDraft(emptyDraft());
      return { here: presence(), shop: tenantId() };
    },
    onError: (e: unknown, { again, ...wish }: Draft & { again?: Run }, context) => {
      const empty = !draft().prompt && !draft().pictures.length;
      const lost = !again && empty && context?.shop === tenantId();
      if (!context?.here() && !lost) return;
      setError(() => e);
      if (empty) {
        setDraft(wish);
        if (again) setPicked(again.id);
      }
      void refresh();
    },
  }));
  const sending = () => send.isPending && send.context?.here() !== false;
  const begin = () => {
    setError(undefined);
    return { here: presence() };
  };
  const fail = (e: unknown, _: unknown, context: ReturnType<typeof begin> | undefined) => {
    if (context?.here()) setError(() => e);
  };
  const full = createMutation(() => ({
    mutationFn: async (prompt: string) => {
      const here = presence();
      const from = goesOnFrom();
      const run = await startRun({ prompt, continues_run_id: from?.id });
      await started(run, from, here);
    },
    onMutate: begin,
    onError: fail,
  }));
  const instead = () => {
    const waiting = direct.proposed();
    if (waiting) full.mutate(waiting.wishes.join("\n"));
  };
  const prepareAgain = () => send.mutate(emptyDraft(direct.take().join("\n")));
  const act = createMutation(() => ({
    mutationFn: ({ run, action }: { run: Run; action: "cancel" | "discard" }) => {
      const at = { params: { header: tenantHeader(), path: { id: run.id } } };
      return unwrap(
        action === "cancel"
          ? api.POST("/admin/v1/themes/ai-runs/{id}/cancel", at)
          : api.POST("/admin/v1/themes/ai-runs/{id}/discard", at),
      );
    },
    onMutate: begin,
    onSuccess: async (run: Run, { action }, { here }) => {
      if (action === "discard") {
        if (here()) setPicked(run.continues_run_id ?? null);
        showToast({ title: t("themes.chat.discarded"), closeLabel: t("common.close") });
      }
      await refresh();
    },
    onError: fail,
  }));
  const test = createMutation(() => ({
    mutationFn: async (run: Run) => {
      const header = tenantHeader();
      if (run.status === "succeeded")
        await unwrap(
          api.POST("/admin/v1/themes/ai-runs/{id}/accept", {
            params: { header, path: { id: run.id } },
          }),
        );
      return unwrap(
        api.POST("/admin/v1/insights/{id}/experiments", {
          params: { header, path: { id: run.insight_id ?? "" } },
          body: { revision_id: run.revision_id ?? "" },
        }),
      );
    },
    onMutate: begin,
    onSuccess: async (made: Schemas["Experiment"], _: Run, { here }) => {
      await Promise.all(
        ["insights", "experiments"].map((key) =>
          qc.invalidateQueries({ queryKey: tenantKey(key) }),
        ),
      );
      if (here()) navigate(`/experiments/${made.id}`);
    },
    onError: async (e: unknown, run: Run, context) => {
      fail(e, run, context);
      await refresh();
    },
  }));

  const next = (problem: Exclude<Problem, "quota">, run: Run) => {
    if (problem === "again")
      send.mutate({ prompt: run.prompt, pictures: run.pictures, again: run });
    else if (problem === "checks")
      send.mutate({ ...emptyDraft(t("themes.chat.repairWish")), again: run });
    else {
      setPicked(run.id);
      setDraft({ prompt: run.prompt, pictures: run.pictures });
      focusComposer();
    }
  };
  const openConversation = (run: Run | undefined) => {
    const unanswered = sorting;
    if (unanswered && !draft().prompt) setDraft(unanswered);
    sorting = undefined;
    setPicked(run?.id ?? null);
    setSaid([]);
    setListing(false);
    setInsight(undefined);
    direct.clear();
    setError(undefined);
  };
  const start = () => {
    openConversation(undefined);
    focusComposer();
  };

  const decision = createMemo(() => {
    if (!props.canEdit) return undefined;
    const lastDirect = direct.last();
    const run = tip();
    const directIsLast =
      lastDirect && (!run || Date.parse(lastDirect.at) > Date.parse(run.created_at));
    if (directIsLast && direct.proposed()) return { kind: "direct" } as const;
    if (directIsLast && direct.canUndo()) return { kind: "undo-direct" } as const;
    const version = versionOf(run);
    if (!run || !version) return undefined;
    if (inShop() && !directIsLast) {
      const before = previousVersion(props.versions);
      return before ? ({ kind: "undo-run", version: before } as const) : undefined;
    }
    const ready = version.status === "ready" && ["succeeded", "accepted"].includes(run.status);
    return ready && seen()?.id === version.id
      ? ({ kind: "run", run, version } as const)
      : undefined;
  });
  const decisionFor = <K extends NonNullable<ReturnType<typeof decision>>["kind"]>(kind: K) => {
    const d = decision();
    return d?.kind === kind
      ? (d as Extract<NonNullable<ReturnType<typeof decision>>, { kind: K }>)
      : undefined;
  };
  const busy = () =>
    sending() || full.isPending || act.isPending || test.isPending || direct.busy();

  const status = () => {
    if (sending()) return t("themes.chat.sorting");
    if (active()) {
      const run = detail.data?.run;
      const phase = run && runPhase(run, detail.data?.steps ?? [], props.versions);
      return phase ? t(`themes.ai.phases.${phase}`) : "";
    }
    return decision()?.kind === "run" || decision()?.kind === "direct"
      ? t("themes.chat.decide")
      : "";
  };
  const entries = createMemo(() => conversation(thread(), direct.groups()), [] as string[], {
    equals: (a, b) => a.join() === b.join(),
  });
  const entry = (key: string): JSX.Element => {
    const [kind, id] = key.split(" ");
    if (kind === "direct")
      return (
        <Show when={direct.groups().find((g) => g.id === id)}>
          {(group) => (
            <DirectMessage
              group={group()}
              starting={full.isPending}
              off={busy()}
              onFull={props.canEdit && !working() && !direct.obstacle() ? instead : undefined}
            />
          )}
        </Show>
      );
    return (
      <Show when={thread().find((s) => s.run.id === id)}>
        {(step) => (
          <RunMessage
            step={step()}
            shown={step().run.id === tip()?.id}
            alone={thread().length === 1}
            versions={props.versions}
            canAct={props.canEdit && !busy()}
            stopping={act.isPending}
            onShow={(run) => {
              setPicked(run.id);
              setView("preview");
            }}
            onStop={(run) => act.mutate({ run, action: "cancel" })}
            onNext={next}
          />
        )}
      </Show>
    );
  };

  const bar = (tone: "turn" | "success", text: string, actions: JSX.Element) => (
    <Alert tone={tone} actions={actions}>
      {text}
    </Alert>
  );
  const toPreview = () => (
    <Show when={view() === "chat"}>
      <Button class="@4xl:hidden" onClick={() => setView("preview")}>
        {t("themes.chat.look")}
      </Button>
    </Show>
  );
  const decide = () => (
    <Switch>
      <Match when={decisionFor("direct")}>
        <Show
          when={direct.obstacle()}
          fallback={bar(
            "turn",
            t("themes.chat.decide"),
            <>
              <Button
                variant="confirm"
                loading={direct.publishing()}
                disabled={busy()}
                onClick={direct.publish}
              >
                {t("themes.direct.publish")}
              </Button>
              {toPreview()}
              <Button category="tertiary" disabled={busy()} onClick={() => direct.drop("dropped")}>
                {t("themes.ai.discard")}
              </Button>
            </>,
          )}
        >
          {(o) => (
            <Alert
              tone="warning"
              live
              actions={
                <>
                  <Show
                    when={!o().again}
                    fallback={
                      <Button variant="confirm" disabled={busy()} onClick={prepareAgain}>
                        {t("themes.direct.again")}
                      </Button>
                    }
                  >
                    <Button
                      variant={o().href ? "default" : "confirm"}
                      loading={full.isPending}
                      disabled={busy()}
                      onClick={instead}
                    >
                      {t("themes.direct.full")}
                    </Button>
                  </Show>
                  <Button
                    category="tertiary"
                    disabled={busy()}
                    onClick={() => direct.drop("dropped")}
                  >
                    {t("themes.ai.discard")}
                  </Button>
                </>
              }
            >
              {o().text}{" "}
              <Show when={o().href}>
                {(href) => (
                  <A href={href()} class={linkClass}>
                    {o().label}
                  </A>
                )}
              </Show>
            </Alert>
          )}
        </Show>
      </Match>
      <Match when={decisionFor("undo-direct")}>
        {bar(
          "success",
          t("themes.direct.live"),
          <Button icon="undo" loading={direct.undoing()} disabled={busy()} onClick={direct.undo}>
            {t("themes.direct.undo")}
          </Button>,
        )}
      </Match>
      <Match when={decisionFor("undo-run")}>
        {(d) =>
          bar(
            "success",
            t("themes.direct.live"),
            <Button
              icon="undo"
              disabled={busy()}
              onClick={() => setPublishing({ version: d().version })}
            >
              {t("themes.direct.undo")}
            </Button>,
          )
        }
      </Match>
      <Match when={decisionFor("run")}>
        {(d) =>
          bar(
            "turn",
            [t("themes.chat.decide"), d().run.continues_run_id && t("themes.chat.decideAll")]
              .filter(Boolean)
              .join(" "),
            <>
              <Button
                variant="confirm"
                disabled={busy()}
                onClick={() =>
                  setPublishing({
                    version: d().version,
                    accept: d().run.status === "succeeded" ? d().run.id : undefined,
                  })
                }
              >
                {t("themes.direct.publish")}
              </Button>
              {toPreview()}
              <Show when={d().run.insight_id}>
                <Button
                  loading={test.isPending}
                  disabled={busy()}
                  onClick={() => test.mutate(d().run)}
                >
                  {t("themes.ai.testIt")}
                </Button>
              </Show>
              <Show when={d().run.status === "succeeded"}>
                <Button
                  category="tertiary"
                  disabled={busy()}
                  onClick={() => act.mutate({ run: d().run, action: "discard" })}
                >
                  {t("themes.ai.discard")}
                </Button>
              </Show>
            </>,
          )
        }
      </Match>
    </Switch>
  );

  const Earlier = () => (
    <ul class="flex flex-col gap-1">
      <For
        each={otherDesigns(items(), tip()?.chain_id)}
        fallback={<li class="text-sm text-muted-foreground">{t("themes.chat.noEarlier")}</li>}
      >
        {(run) => (
          <li>
            <button
              type="button"
              class="flex w-full flex-col gap-0.5 rounded-md px-3 py-2 text-left text-sm hover:bg-muted"
              onClick={() => openConversation(run)}
            >
              <span class="line-clamp-2 text-heading wrap-anywhere">{run.prompt}</span>
              <span class="figures text-xs text-muted-foreground">
                {formatDateTime(run.created_at)} ·{" "}
                {versionOf(run)?.active
                  ? t("themes.chat.inShop")
                  : t(`themes.ai.statuses.${run.status as "failed"}`)}
              </span>
            </button>
          </li>
        )}
      </For>
    </ul>
  );

  return (
    <>
      <p role="status" class="sr-only">
        {status()}
      </p>
      <div class="mb-3 @4xl:hidden">
        <SegmentedControl
          label={t("themes.chat.view")}
          hideLabel
          value={view()}
          options={[
            { value: "chat", label: t("themes.chat.chat") },
            { value: "preview", label: t("homePage.preview") },
          ]}
          onChange={(value) => setView(value === "preview" ? "preview" : "chat")}
        />
      </div>
      <div class="grid gap-4 @4xl:h-[calc(100dvh-12.5rem)] @4xl:min-h-[34rem] @4xl:grid-cols-[25rem_minmax(0,1fr)]">
        <section
          aria-label={t("themes.chat.chat")}
          class="min-h-0 flex-col rounded-lg border border-border bg-background @4xl:flex"
          classList={{ hidden: view() !== "chat", flex: view() === "chat" }}
        >
          <header class="flex shrink-0 flex-wrap items-center gap-1 border-b border-border py-2 pr-2 pl-4">
            <div class="mr-auto flex items-center gap-2">
              <h2 class="text-base font-semibold text-heading @max-4xl:sr-only">
                {t(listing() ? "themes.chat.earlier" : "themes.chat.chat")}
              </h2>
              <Show when={runs.data?.provider === "fake"}>
                <Badge tone="info">{t("ai.demo")}</Badge>
              </Show>
            </div>
            <Button
              category="tertiary"
              iconOnly
              icon={listing() ? "arrow-left" : "history"}
              aria-label={t(listing() ? "themes.chat.backToChat" : "themes.chat.earlier")}
              aria-expanded={listing()}
              onClick={() => setListing(!listing())}
            />
            <Button
              category="tertiary"
              iconOnly
              icon="new-chat"
              aria-label={t("themes.chat.new")}
              onClick={start}
            />
          </header>
          <Show
            when={!listing()}
            fallback={
              <div class="min-h-0 flex-1 overflow-y-auto p-2">
                <Earlier />
              </div>
            }
          >
            <Log follow={`${entries().join()} ${sending()} ${decision()?.kind} ${tip()?.status}`}>
              <Show when={!runs.data}>
                <QueryState query={runs}>{() => null}</QueryState>
              </Show>
              <Show when={runs.data && entries().length === 0 && !sending()}>
                <Hello
                  demo={runs.data?.provider === "fake"}
                  canAsk={props.canEdit}
                  onPick={(prompt) => {
                    setDraft((d) => ({ ...d, prompt }));
                    focusComposer();
                  }}
                />
              </Show>
              <ol class="flex flex-col gap-6 empty:hidden">
                <For each={entries()}>{(key) => <li>{entry(key)}</li>}</For>
                <Show when={sending() && send.variables}>
                  {(wish) => (
                    <li>
                      <Pending text={wish().prompt} />
                    </li>
                  )}
                </Show>
              </ol>
            </Log>
            <Show when={props.canEdit}>
              <div
                class="z-10 shrink-0 border-t border-border bg-background px-3 pt-3 empty:hidden @max-4xl:sticky @max-4xl:bottom-(--bottom-bar)"
                classList={{ "@max-4xl:pb-3": Boolean(decision()), hidden: !decision() }}
              >
                {decide()}
              </div>
              <div
                class="z-10 flex shrink-0 flex-col gap-3 rounded-b-lg border-border bg-background p-3"
                classList={{
                  "border-t @max-4xl:sticky @max-4xl:bottom-(--bottom-bar)": !decision(),
                }}
              >
                <Show when={direct.failure()}>
                  {(text) => <Alert tone="error">{text()}</Alert>}
                </Show>
                <Show when={elsewhere()}>
                  {(run) => <WorkingNote run={run()} onShow={openConversation} />}
                </Show>
                <Show
                  when={runs.data?.provider !== "disabled"}
                  fallback={
                    <Alert tone="neutral" title={t("assistant.off")}>
                      {t("assistant.offHint")}
                    </Alert>
                  }
                >
                  <Composer
                    ref={(el) => {
                      form = el;
                      if (draft().prompt) focusComposer();
                    }}
                    draft={draft()}
                    setDraft={setDraft}
                    main={!decision()}
                    sending={sending()}
                    waits={Boolean(working()) || full.isPending || direct.busy()}
                    from={earlierWish()}
                    error={error()}
                    onSend={() => send.mutate({ ...draft(), prompt: draft().prompt.trim() })}
                  />
                </Show>
              </div>
            </Show>
          </Show>
        </section>
        <section
          aria-label={t("homePage.preview")}
          class="min-h-0 min-w-0 flex-col gap-3 @4xl:flex"
          classList={{ hidden: view() !== "preview", flex: view() === "preview" }}
        >
          <Show when={link.isError}>
            <Alert tone="error">{errorMessage(link.error)}</Alert>
          </Show>
          <Stage
            changed={changed()}
            live={runs.isPending || (built() && link.isPending) ? undefined : liveLink.data?.url}
            direct={direct}
          />
          <div class="sticky bottom-(--bottom-bar) z-10 bg-ground py-2 empty:hidden @4xl:hidden">
            <Show when={view() === "preview"}>
              <Show when={direct.failure() ?? (error() ? errorMessage(error()) : undefined)}>
                {(text) => (
                  <Alert tone="error" class="mb-2">
                    {text()}
                  </Alert>
                )}
              </Show>
              {decide()}
            </Show>
          </div>
        </section>
      </div>
      <PublishDialog
        version={publishing()?.version}
        live={live()}
        accept={publishing()?.accept}
        words={{ title: t("themes.chat.publishTitle"), confirm: t("themes.direct.publish") }}
        onClose={() => setPublishing(undefined)}
        onFailed={(e) => setError(() => e)}
      />
    </>
  );
}
