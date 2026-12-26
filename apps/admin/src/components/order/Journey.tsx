import { Icon, type IconName } from "@platform/ui";
import { For, type JSX, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import {
  type JourneyFacts,
  type JourneyLine,
  type JourneyTone,
  journey,
  type StepState,
} from "../../lib/order-journey.ts";
import { lateText, viewMoney } from "./shared.tsx";

const bars: Record<StepState, string> = {
  done: "bg-success-600",
  turn: "bg-turn",
  now: "bg-info-600",
  problem: "bg-error-600",
  closed: "bg-border-strong",
  ahead: "bg-border",
};
const words: Record<JourneyTone, string> = {
  done: "text-foreground",
  turn: "text-turn-700",
  now: "text-foreground",
  problem: "text-error-700",
  closed: "text-muted-foreground",
};
const icons: Record<JourneyTone, IconName> = {
  done: "check-circle",
  turn: "information-o",
  now: "history",
  problem: "warning",
  closed: "archive",
};

export function sentence(line: JourneyLine): string {
  if (line.key === "return_late" && line.days) return lateText(line.days);
  return t(`journey.said.${line.key}`, {
    amount: line.amount ? viewMoney(line.amount) : "",
  });
}

const Bar = (props: { state: StepState }) => (
  <span aria-hidden="true" class={`block h-1.5 rounded-full ${bars[props.state]}`} />
);

export function Journey(props: { order: JourneyFacts }) {
  const now = () => journey(props.order);
  const progress = () => {
    const steps = now().steps;
    const at = steps?.findIndex((step) => step.state !== "done") ?? -1;
    const step = steps?.[at];
    if (step) return t("journey.progress", { step: at + 1, name: t(`journey.steps.${step.key}`) });
    return steps && t("journey.allDone");
  };
  return (
    <div class="grid min-w-0 gap-1 text-xs">
      <Show when={now().steps}>
        {(steps) => (
          <div class="grid max-w-56 grid-cols-4 gap-1">
            <For each={steps()}>{(step) => <Bar state={step.state} />}</For>
          </div>
        )}
      </Show>
      <For each={now().lines}>
        {(line, i) => (
          <p class={`flex gap-1 ${words[line.tone]} ${i() ? "" : "font-semibold"}`}>
            <Show when={!now().steps}>
              <Icon name={icons[line.tone]} size={14} class="mt-0.5" />
            </Show>
            <span class="min-w-0">
              <Show when={progress()}>{(text) => <span class="sr-only">{text()} </span>}</Show>
              {sentence(line)}
            </span>
          </p>
        )}
      </For>
    </div>
  );
}

export function JourneyPanel(props: { order: JourneyFacts; children?: JSX.Element }) {
  const now = () => journey(props.order);
  return (
    <section
      aria-label={t("journey.label")}
      class="mb-4 grid gap-4 rounded-lg border border-border bg-background p-4 sm:p-5"
    >
      <Show when={now().steps}>
        {(steps) => (
          <ol class="grid grid-cols-4 gap-1.5 sm:gap-2">
            <For each={steps()}>
              {(step) => (
                <li
                  aria-current={step.state === "turn" || step.state === "now" ? "step" : undefined}
                  class="grid content-start gap-1.5"
                >
                  <Bar state={step.state} />
                  <span
                    class={`text-xs sm:text-sm ${
                      step.state === "ahead"
                        ? "text-muted-foreground"
                        : step.state === "done"
                          ? "text-foreground"
                          : "font-semibold text-heading"
                    }`}
                  >
                    {t(`journey.steps.${step.key}`)}
                    <span class="sr-only">, {t(`journey.states.${step.state}`)}</span>
                  </span>
                </li>
              )}
            </For>
          </ol>
        )}
      </Show>
      <div class="grid gap-1">
        <For each={now().lines}>
          {(line, i) => (
            <p
              class={`flex items-start gap-2 ${words[line.tone]} ${i() ? "text-sm" : "font-semibold"}`}
            >
              <Show when={!now().steps}>
                <Icon name={icons[line.tone]} class="mt-0.5" />
              </Show>
              {sentence(line)}
            </p>
          )}
        </For>
      </div>
      {props.children}
    </section>
  );
}

export function NextStep(props: {
  title: string;
  hint: string;
  turn: boolean;
  children: JSX.Element;
}) {
  return (
    <div
      class={`flex flex-wrap items-center justify-between gap-x-6 gap-y-3 rounded-md p-4 ${
        props.turn ? "bg-turn-50 text-turn-700" : "bg-subtle text-muted-foreground"
      }`}
    >
      <div class="grid min-w-0 max-w-2xl gap-0.5">
        <h2 class="font-semibold text-heading">{props.title}</h2>
        <p class="text-sm">{props.hint}</p>
      </div>
      <div class="flex flex-wrap items-start gap-2">{props.children}</div>
    </div>
  );
}
