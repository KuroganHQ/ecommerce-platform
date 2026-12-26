import { Alert, Button, buttonClass, Icon, Spinner } from "@platform/ui";
import { A } from "@solidjs/router";
import { createQuery } from "@tanstack/solid-query";
import {
  createEffect,
  createMemo,
  For,
  type JSX,
  Match,
  on,
  onCleanup,
  Show,
  Switch,
} from "solid-js";
import { locale, t } from "../../../i18n/index.ts";
import { formatNumber } from "../../../lib/analytics.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../../lib/api.ts";
import { replyBlocks } from "../../../lib/assistant.ts";
import { tenantKey } from "../../../lib/me.ts";
import { type Problem, problemOf, workSteps } from "../../../lib/theme-chat.ts";
import {
  type chainSteps,
  parseReport,
  RUN_ACTIVE,
  type RunPhase,
  runPhase,
  slowPages,
} from "../../../lib/themes.ts";
import { Sent, Working } from "../../assistant/messages.tsx";
import { QueryState } from "../../Page.tsx";
import { RunDetails } from "../../ThemeAiEditor.tsx";
import { Changes, type DirectGroup } from "../DirectChange.tsx";

export type Run = Schemas["AiThemeRunSummary"];
export type Version = Schemas["RevisionSummary"];
export type Step = ReturnType<typeof chainSteps<Run>>[number];

export const useRun = (id: () => string | undefined) =>
  createQuery(() => ({
    queryKey: tenantKey("theme-ai-run", id()),
    enabled: Boolean(id()),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/themes/ai-runs/{id}", {
          params: { header: tenantHeader(), path: { id: id() ?? "" } },
        }),
      ),
    refetchInterval: (q: { state: { data?: Schemas["AiThemeRunDetail"] } }) =>
      RUN_ACTIVE.has(q.state.data?.run.status ?? "") ? 2000 : false,
  }));

export function Log(props: { follow: string; children: JSX.Element }) {
  let box: HTMLElement | undefined;
  let end: HTMLDivElement | undefined;
  createEffect(
    on(
      () => props.follow,
      () => {
        const frame = requestAnimationFrame(() => {
          if (box) box.scrollTop = box.scrollHeight;
          end?.scrollIntoView({ block: "nearest" });
        });
        onCleanup(() => cancelAnimationFrame(frame));
      },
      { defer: true },
    ),
  );
  return (
    <section
      ref={box}
      aria-label={t("themes.chat.messages")}
      // biome-ignore lint/a11y/noNoninteractiveTabindex: the scrollable region must be reachable by keyboard
      tabIndex={0}
      class="relative min-h-0 flex-1 p-4 @4xl:overflow-y-auto"
    >
      {props.children}
      <div ref={end} class="scroll-mb-64 @4xl:scroll-mb-0" />
    </section>
  );
}

const SUGGESTIONS = ["buy", "corners", "reviews", "photos"] as const;

export function Pending(props: { text: string }) {
  return (
    <div class="flex flex-col gap-3">
      <Sent text={props.text} />
      <Working text={t("themes.chat.sorting")} />
    </div>
  );
}

export function Hello(props: { demo: boolean; canAsk: boolean; onPick: (wish: string) => void }) {
  return (
    <div class="flex flex-col gap-4 text-sm">
      <div class="flex flex-col gap-1">
        <p class="font-semibold text-heading">{t("themes.chat.hello")}</p>
        <p class="text-muted-foreground">{t("themes.chat.helloHint")}</p>
        <Show when={props.demo}>
          <p class="text-muted-foreground">{t("ai.demoHint")}</p>
        </Show>
      </div>
      <ul class="flex flex-col items-start gap-2">
        <For each={props.canAsk ? SUGGESTIONS : []}>
          {(key) => (
            <li>
              <button
                type="button"
                class="min-h-control rounded-md border border-border px-3 py-2 text-left hover:bg-subtle"
                onClick={() => props.onPick(t(`themes.chat.suggest.${key}`))}
              >
                {t(`themes.chat.suggest.${key}`)}
              </button>
            </li>
          )}
        </For>
      </ul>
    </div>
  );
}

function Work(props: { phase: RunPhase }) {
  return (
    <ol class="flex flex-col gap-1.5 text-sm">
      <For each={workSteps(props.phase)}>
        {({ step, state }) => (
          <li
            class="flex items-start gap-2"
            classList={{
              "font-semibold text-heading": state === "now",
              "text-muted-foreground": state !== "now",
            }}
            aria-current={state === "now" ? "step" : undefined}
          >
            <span class="mt-0.5 grid size-4 shrink-0 place-items-center">
              <Switch fallback={<span class="size-1.5 rounded-full bg-border-strong" />}>
                <Match when={state === "now"}>
                  <Spinner size="sm" />
                </Match>
                <Match when={state === "done"}>
                  <Icon name="check" class="text-success-600" />
                </Match>
              </Switch>
            </span>
            {t(`themes.chat.work.${step}`)}
          </li>
        )}
      </For>
    </ol>
  );
}

function Said(props: { text: string }) {
  return (
    <div class="flex flex-col gap-2 text-sm break-words">
      <For each={replyBlocks(props.text)}>
        {(block) =>
          block.kind === "paragraph" ? (
            <p>{block.text}</p>
          ) : (
            <ul class="ml-4 flex list-disc flex-col gap-1">
              <For each={block.items}>{(item) => <li>{item}</li>}</For>
            </ul>
          )
        }
      </For>
    </div>
  );
}

export interface Acts {
  onShow: (run: Run) => void;
  onStop: (run: Run) => void;
  stopping: boolean;
  onNext: (problem: Exclude<Problem, "quota">, run: Run) => void;
  canAct: boolean;
}

export function RunMessage(
  props: Acts & {
    step: Step;
    shown: boolean;
    alone: boolean;
    versions: readonly Version[];
  },
) {
  const detail = useRun(() => props.step.run.id);
  const run = () => detail.data?.run ?? props.step.run;
  const active = () => RUN_ACTIVE.has(run().status);
  const report = createMemo(() => parseReport(detail.data?.report ?? {}));
  const slow = () => slowPages(report());
  const version = () => props.versions.find((v) => v.id === run().revision_id);
  const problem = () => (run().status === "failed" ? problemOf(run().error ?? "") : undefined);
  const next = (p: Problem) =>
    p === "quota" ? (
      <A href="/settings/ai" class={buttonClass()}>
        {t("themes.chat.next.quota")}
      </A>
    ) : (
      <Show when={props.canAct}>
        <Button onClick={() => props.onNext(p, run())}>{t(`themes.chat.next.${p}`)}</Button>
      </Show>
    );
  return (
    <article aria-label={props.step.run.prompt} class="flex flex-col gap-3">
      <Sent text={props.step.run.prompt} />
      <Show when={props.step.branchedFrom || props.step.run.pictures.length}>
        <p class="self-end text-xs text-muted-foreground wrap-anywhere">
          {[
            props.step.branchedFrom &&
              t("themes.chat.fromWish", { number: props.step.branchedFrom }),
            props.step.run.pictures.length &&
              t("themes.ai.picturesOf", {
                names: props.step.run.pictures.map((p) => p.name).join(", "),
              }),
          ]
            .filter(Boolean)
            .join(" · ")}
        </p>
      </Show>
      <Show when={detail.data} fallback={<QueryState query={detail}>{() => null}</QueryState>}>
        {(d) => (
          <>
            <Show when={active()}>
              <Work phase={runPhase(run(), d().steps, props.versions)} />
              <p class="text-sm text-muted-foreground">{t("themes.chat.takes")}</p>
              <Show when={props.canAct && !run().cancel_requested}>
                <div>
                  <Button loading={props.stopping} onClick={() => props.onStop(run())}>
                    {t("themes.ai.cancel")}
                  </Button>
                </div>
              </Show>
            </Show>
            <Show when={!active() && d().summary}>{(text) => <Said text={text()} />}</Show>
            <Show when={["succeeded", "accepted"].includes(run().status)}>
              <p class="flex items-start gap-1.5 text-sm text-success-700">
                <Icon name="check-circle" class="mt-0.5 shrink-0 text-success-600" />
                {t(slow().length ? "themes.chat.checkedSlow" : "themes.chat.checked")}
              </p>
            </Show>
            <Show when={problem()}>
              {(p) => (
                <Alert tone="error" actions={next(p())}>
                  {t(`themes.chat.problems.${p()}`)}
                </Alert>
              )}
            </Show>
            <For each={active() ? [] : slow()}>
              {(p) => (
                <p class="text-sm text-muted-foreground">
                  {t(`themes.ai.slow.${p.kind as "home"}`, {
                    seconds: formatNumber(p.seconds, locale()),
                    target: formatNumber(p.target, locale()),
                  })}
                </p>
              )}
            </For>
            <Show when={run().status === "cancelled"}>
              <p class="text-sm text-muted-foreground">{t("themes.chat.stopped")}</p>
            </Show>
            <Show when={run().status === "discarded"}>
              <p class="text-sm text-muted-foreground">{t("themes.chat.discarded")}</p>
            </Show>
            <Show when={!active() && version()}>
              {(v) => (
                <p class="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
                  <Show when={v().active}>
                    <span class="font-semibold text-success-700">{t("themes.chat.inShop")}</span>
                  </Show>
                  <Show when={!props.shown} fallback={!props.alone && t("themes.chat.shown")}>
                    <Button size="small" onClick={() => props.onShow(run())}>
                      {t("themes.chat.show")}
                    </Button>
                  </Show>
                </p>
              )}
            </Show>
            <Show when={!active()}>
              <RunDetails detail={d()}>
                <Show when={report().failures.length || run().error}>
                  <div>
                    <h4 class="mb-1 text-sm font-semibold text-heading">{t("themes.ai.checks")}</h4>
                    <ul class="list-disc pl-5 text-sm text-error-700">
                      <For
                        each={report().failures.length ? report().failures : [run().error ?? ""]}
                      >
                        {(f) => <li class="break-words whitespace-pre-wrap">{f}</li>}
                      </For>
                    </ul>
                  </div>
                </Show>
              </RunDetails>
            </Show>
          </>
        )}
      </Show>
    </article>
  );
}

export function DirectMessage(props: {
  group: DirectGroup;
  onFull: (() => void) | undefined;
  starting: boolean;
  off: boolean;
}) {
  const said = () => {
    const { stage } = props.group;
    return stage === "proposed" || stage === "live" ? undefined : t(`themes.direct.${stage}`);
  };
  return (
    <article aria-label={props.group.wishes.join(", ")} class="flex flex-col gap-3">
      <For each={props.group.wishes}>{(wish) => <Sent text={wish} />}</For>
      <Show
        when={props.group.change}
        fallback={
          <p class="text-sm">
            {t(
              props.group.stage === "asToday" ? "themes.direct.asToday" : "themes.direct.noChange",
            )}
          </p>
        }
      >
        {(change) => (
          <>
            <Changes group={props.group} change={change()} />
            <Show when={said()}>
              {(text) => <p class="text-sm text-muted-foreground">{text()}</p>}
            </Show>
            <Show when={props.group.stage === "live"}>
              <p class="flex items-start gap-1.5 text-sm text-success-700">
                <Icon name="check-circle" class="mt-0.5 shrink-0 text-success-600" />
                {t("themes.direct.live")}
              </p>
            </Show>
            <Show when={props.group.stage === "proposed" && props.onFull}>
              {(start) => (
                <div class="-ml-3">
                  <Button
                    category="tertiary"
                    size="small"
                    loading={props.starting}
                    disabled={props.off}
                    onClick={() => start()()}
                  >
                    {t("themes.direct.full")}
                  </Button>
                </div>
              )}
            </Show>
          </>
        )}
      </Show>
    </article>
  );
}
