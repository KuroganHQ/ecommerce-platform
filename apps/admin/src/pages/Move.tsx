import { Alert, Button, buttonClass, Card, ConfirmDialog, ProgressBar } from "@platform/ui";
import { A, useSearchParams } from "@solidjs/router";
import { createMutation, useIsMutating, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, type JSX, Match, Show, Switch } from "solid-js";
import { Files, savingAnswer } from "../components/move/Files.tsx";
import { Keys } from "../components/move/Keys.tsx";
import { OldShop } from "../components/move/OldShop.tsx";
import { Pictures, Report } from "../components/move/Report.tsx";
import { NeverMoves, Start } from "../components/move/Start.tsx";
import { moveError, runError, useMoves } from "../components/move/shared.ts";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { formatDateTime, locale, t } from "../i18n/index.ts";
import { formatNumber } from "../lib/analytics.ts";
import { api, idempotencyKey, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import {
  hasKeys,
  isBusy,
  type Move,
  platformOf,
  resultOf,
  shownMove,
  stepOf,
  written,
} from "../lib/moving.ts";
import { useMarkets } from "../lib/queries.ts";

const STEPS = ["shop", "files", "check", "move"] as const;

export default function MovePage() {
  const qc = useQueryClient();
  const [params] = useSearchParams();
  const query = useMoves();
  const [editing, setEditing] = createSignal(false);
  const [fresh, setFresh] = createSignal(false);
  const shown = () => (fresh() ? undefined : shownMove(query.data?.items ?? []));
  const put = (m: Move) => {
    qc.setQueryData(tenantKey("moves"), (old: Schemas["MoveList"] | undefined) => ({
      items: [m, ...(old?.items ?? []).filter((x) => x.id !== m.id)],
    }));
    void qc.invalidateQueries({ queryKey: tenantKey("moves") });
  };
  let heading: HTMLDivElement | undefined;
  createEffect((before: string | undefined) => {
    const now = shown()?.status;
    if (before && now && before !== now) {
      heading?.scrollIntoView({ block: "start" });
      heading?.focus({ preventScroll: true });
    }
    return now;
  });
  return (
    <>
      <PageHeader title={t("move.title")} description={t("move.lead")} />
      <Show
        when={query.data !== undefined}
        fallback={<QueryState query={query}>{() => null}</QueryState>}
      >
        <div class="flex max-w-4xl flex-col gap-5">
          <div ref={heading} tabindex="-1" class="outline-none">
            <StepLine
              at={stepOf(shown(), editing())}
              done={shown()?.status === "done"}
              byKey={shown()?.way === "connection"}
            />
          </div>
          <Show
            when={shown()?.id}
            keyed
            fallback={
              <Start
                from={typeof params.from === "string" ? params.from : undefined}
                onStarted={(m) => {
                  setFresh(false);
                  setEditing(false);
                  put(m);
                }}
              />
            }
          >
            {(id) => (
              <Show when={shown()?.id === id ? shown() : undefined}>
                {(m) => (
                  <Open
                    move={m()}
                    editing={editing()}
                    setEditing={setEditing}
                    onChange={put}
                    onAnother={() => setFresh(true)}
                  />
                )}
              </Show>
            )}
          </Show>
        </div>
      </Show>
    </>
  );
}

function StepLine(props: { at: 1 | 2 | 3 | 4; done: boolean; byKey: boolean }) {
  const label = (step: (typeof STEPS)[number]) =>
    t(`move.steps.${step === "files" && props.byKey ? "key" : step}`);
  const name = () => label(STEPS[props.at - 1] ?? "shop");
  return (
    <>
      <p class="sr-only">{t("move.step", { n: props.at, name: name() })}</p>
      <ol aria-hidden="true" class="grid grid-cols-4 gap-2 text-xs sm:text-sm">
        <For each={STEPS}>
          {(step, i) => {
            const past = () => props.done || i() + 1 < props.at;
            const now = () => !props.done && i() + 1 === props.at;
            return (
              <li
                class="flex flex-col gap-1.5 border-t-4 pt-2"
                classList={{
                  "border-success-600 text-foreground": past(),
                  "border-accent-600 font-semibold text-heading": now(),
                  "border-border text-muted-foreground": !past() && !now(),
                }}
              >
                {label(step)}
              </li>
            );
          }}
        </For>
      </ol>
    </>
  );
}

type Action = "read" | "write" | "resume" | "cancel" | "pictures";

function Open(props: {
  move: Move;
  editing: boolean;
  setEditing: (on: boolean) => void;
  onChange: (m: Move) => void;
  onAnother: () => void;
}) {
  const [ending, setEnding] = createSignal(false);
  const m = () => props.move;
  const platform = () => platformOf(m().platform);
  const act = createMutation(() => ({
    mutationFn: (what: Action) => {
      const params = { header: tenantHeader(), path: { id: m().id } };
      switch (what) {
        case "read":
          return unwrap(api.POST("/admin/v1/moves/{id}/read", { params, body: {} }));
        case "write":
          return unwrap(api.POST("/admin/v1/moves/{id}/write", { params }));
        case "resume":
          return unwrap(api.POST("/admin/v1/moves/{id}/resume", { params }));
        case "cancel":
          return unwrap(api.POST("/admin/v1/moves/{id}/cancel", { params }));
        case "pictures":
          return unwrap(api.POST("/admin/v1/moves/{id}/pictures/retry", { params }));
      }
    },
    onSuccess: (moved, what) => {
      setEnding(false);
      if (what !== "pictures") props.setEditing(false);
      props.onChange(moved);
    },
    onError: () => setEnding(false),
  }));
  const again = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/moves", {
          params: { header: idempotencyKey() },
          body: {
            platform: m().platform,
            way: m().way,
            address: m().address,
            market_id: m().market_id,
          },
        }),
      ),
    onSuccess: props.onChange,
  }));
  const pending = (what: Action) => act.isPending && act.variables === what;
  const files = () =>
    m().status === "collecting" ||
    props.editing ||
    (m().status === "failed" && m().failed_step === "reading");
  const isGiven = () => {
    const p = platform();
    if (!p) return false;
    if (m().way === "connection") return hasKeys(p, m());
    return p.files.some((f) => m().files[f.kind]?.checked || m().access.includes(f.kind));
  };
  const unmatched = () => Object.values(m().files).some((f) => f.missing.length);
  const answering = useIsMutating(() => ({ mutationKey: savingAnswer }));
  const canRead = () => isGiven() && !unmatched() && answering() === 0;
  const readButton = () => (
    <div class="flex flex-wrap items-center gap-x-4 gap-y-2">
      <Button
        variant="confirm"
        disabled={!canRead()}
        loading={pending("read")}
        onClick={() => act.mutate("read")}
      >
        {t("move.read")}
      </Button>
      <p class="text-sm text-muted-foreground">{t("move.readHint")}</p>
    </div>
  );
  return (
    <>
      <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
        <p class="wrap-anywhere text-sm">{t("move.from", { address: m().address })}</p>
        <Show when={m().status !== "done"}>
          <Button category="tertiary" size="small" onClick={() => setEnding(true)}>
            {t("move.cancel")}
          </Button>
        </Show>
      </div>
      <Show when={act.isError || again.isError}>
        <Alert tone="error">{moveError(act.error ?? again.error)}</Alert>
      </Show>
      <Show when={m().status === "failed"}>
        <Alert
          tone="error"
          title={t("move.failedTitle")}
          actions={
            <Show when={!unmatched()}>
              <Button size="small" loading={pending("resume")} onClick={() => act.mutate("resume")}>
                {t("move.resume")}
              </Button>
            </Show>
          }
        >
          <p>{runError(m())}</p>
          <Show when={!unmatched()}>
            <p>{t("move.failedKept")}</p>
          </Show>
        </Alert>
      </Show>
      <Switch>
        <Match when={files() && platform()}>
          {(p) => (
            <>
              <Show
                when={m().way === "files"}
                fallback={
                  <>
                    <Keys move={m()} platform={p()} onChange={props.onChange} />
                    <Show when={p().rights && hasKeys(p(), m())}>
                      <OldShop move={m()} platform={p()} onChange={props.onChange} />
                    </Show>
                  </>
                }
              >
                <Files move={m()} platform={p()} onChange={props.onChange} />
              </Show>
              {readButton()}
            </>
          )}
        </Match>
        <Match when={m().status === "reading"}>
          <Progress title={t("move.reading")} move={m()} parts={m().report.parts} />
        </Match>
        <Match when={m().status === "ready"}>
          <Heading title={t("move.readyTitle")} text={t("move.readyLead")}>
            <Button onClick={() => props.setEditing(true)}>
              {t(m().way === "connection" ? "move.changeKey" : "move.changeFiles")}
            </Button>
            <Button
              variant="confirm"
              loading={pending("write")}
              onClick={() => act.mutate("write")}
            >
              {t("move.write")}
            </Button>
          </Heading>
          <Report parts={m().report.parts} title={t("move.have")} />
          <NeverMoves />
          <div class="flex flex-wrap justify-end gap-3">
            <Button
              variant="confirm"
              class="max-sm:w-full"
              loading={pending("write")}
              onClick={() => act.mutate("write")}
            >
              {t("move.write")}
            </Button>
          </div>
        </Match>
        <Match when={m().status === "writing" || m().status === "failed"}>
          <Progress title={t("move.writing")} move={m()} parts={m().result.parts} writing />
        </Match>
        <Match when={m().status === "done"}>
          <Heading
            title={t("move.doneTitle")}
            text={t("move.doneLead", {
              time: formatDateTime(m().finished_at ?? m().updated_at),
              address: m().address,
            })}
          />
          <SwitchList
            again={() => again.mutate()}
            pending={again.isPending}
            byKey={m().way === "connection"}
          />
          <Pictures
            pictures={m().pictures}
            retrying={pending("pictures")}
            onRetry={() => act.mutate("pictures")}
          />
          <Report done parts={resultOf(m())} title={t("move.came")} />
          <div>
            <Button category="tertiary" onClick={props.onAnother}>
              {t("move.another")}
            </Button>
          </div>
        </Match>
      </Switch>
      <ConfirmDialog
        open={ending()}
        onOpenChange={setEnding}
        title={t("move.cancelTitle")}
        description={t("move.cancelText")}
        confirmLabel={t("move.cancel")}
        cancelLabel={t("common.cancel")}
        pending={pending("cancel")}
        onConfirm={() => act.mutate("cancel")}
      />
    </>
  );
}

function Heading(props: { title: string; text: string; children?: JSX.Element }) {
  return (
    <div class="flex flex-wrap items-end justify-between gap-3">
      <div class="min-w-0 flex-1 basis-64">
        <h2 class="text-lg font-bold text-heading">{props.title}</h2>
        <p class="text-sm text-pretty">{props.text}</p>
      </div>
      <div class="flex flex-wrap gap-2">{props.children}</div>
    </div>
  );
}

function Progress(props: {
  title: string;
  move: Move;
  parts: Schemas["PartReport"][];
  writing?: boolean;
}) {
  const num = (n: number) => formatNumber(n, locale());
  const sum = () => written(props.move);
  return (
    <Card labelledBy="move-progress" title={props.title}>
      <div class="flex flex-col gap-4 text-sm">
        <Show when={props.writing}>
          <ProgressBar
            showLabel
            tone={isBusy(props.move) ? "info" : "warning"}
            label={t("move.writtenOf", { done: num(sum().done), total: num(sum().total) })}
            max={Math.max(1, sum().total)}
            value={sum().done}
          />
        </Show>
        <dl class="grid grid-cols-2 gap-4 @2xl:grid-cols-4" aria-live="off">
          <For each={props.parts}>
            {(p) => (
              <div class="flex flex-col gap-1">
                <dt class="text-muted-foreground">{t(`move.part.${p.part}`)}</dt>
                <dd class="figures text-lg font-semibold text-heading">{num(p.read)}</dd>
              </div>
            )}
          </For>
        </dl>
        <Show when={props.move.waiting_until}>
          {(at) => <p role="status">{t("move.waiting", { time: formatDateTime(at()) })}</p>}
        </Show>
        <Show when={isBusy(props.move)}>
          <p>{t("move.closeable")}</p>
        </Show>
      </div>
    </Card>
  );
}

function SwitchList(props: { again: () => void; pending: boolean; byKey: boolean }) {
  const markets = useMarkets();
  const shop = () => markets.data?.shop_url;
  const row = "flex flex-wrap items-center gap-x-4 gap-y-2 px-4 py-3.5 text-sm sm:px-5";
  const Step = (step: { n: number; children: JSX.Element; text: string; more?: string }) => (
    <li class={row}>
      <span
        aria-hidden="true"
        class="figures grid size-8 shrink-0 place-items-center rounded-full bg-subtle text-sm font-bold text-muted-foreground"
      >
        {step.n}
      </span>
      <div class="min-w-0 flex-1 basis-56">
        <p class="text-pretty text-heading">{step.text}</p>
        <Show when={step.more}>
          <p class="text-pretty text-muted-foreground">{step.more}</p>
        </Show>
      </div>
      {step.children}
    </li>
  );
  return (
    <Card labelledBy="move-switch" title={t("move.switch.title")} padding="none">
      <ol class="divide-y divide-border">
        <Step n={1} text={t("move.switch.order")}>
          <Show when={shop()}>
            {(url) => (
              <a href={url()} target="_blank" rel="noopener" class={buttonClass({ size: "small" })}>
                {t("move.switch.orderDo")}
              </a>
            )}
          </Show>
        </Step>
        <Step
          n={2}
          text={t("move.switch.again")}
          more={t(props.byKey ? "move.againKeyHint" : "move.againHint")}
        >
          <Button size="small" loading={props.pending} onClick={props.again}>
            {t("move.again")}
          </Button>
        </Step>
        <Step n={3} text={t("move.switch.domain")}>
          <A href="/settings/domains" class={buttonClass({ size: "small" })}>
            {t("move.switch.domainDo")}
          </A>
        </Step>
        <Step n={4} text={t("move.switch.keep")}>
          {null}
        </Step>
      </ol>
    </Card>
  );
}
