import { buttonClass, Card, Icon } from "@platform/ui";
import { A } from "@solidjs/router";
import { For, type JSX, Match, Show, Switch } from "solid-js";
import { t } from "../../i18n/index.ts";
import { useAiUsage, whyWithoutAi } from "../../lib/ai.ts";
import type { OpenStep, PlannedStep, plan } from "../../lib/first-steps.ts";
import { TurnBlock } from "./TurnBlock.tsx";

type Plan = ReturnType<typeof plan>;

export function FirstSteps(props: { plan: Plan; offersStart: boolean }) {
  const required = () => props.plan.required;
  const progress = () => ({
    done: required().filter((s) => s.done).length,
    count: required().length,
  });
  return (
    <>
      <Show when={!props.plan.canSell} fallback={<CanSell plan={props.plan} />}>
        <TurnBlock
          id="first-steps"
          title={t("firstSteps.title")}
          note={props.plan.next && t("firstSteps.progress", progress())}
          waits={Boolean(props.plan.next)}
        >
          <Steps numbered steps={required()} next={props.plan.next} />
          <Show when={!props.plan.next}>
            <div class="flex flex-wrap items-center gap-x-4 gap-y-3 px-4 pt-1 pb-4 sm:px-5">
              <p class="min-w-0 flex-1 basis-60 text-sm">{t("firstSteps.others")}</p>
              <A href="/products" class={buttonClass({}, "max-sm:w-full")}>
                {t("content.seeProducts")}
              </A>
            </div>
          </Show>
        </TurnBlock>
        <Show when={props.offersStart && props.plan.next?.gap !== "bring_products"}>
          <StartOffer />
        </Show>
      </Show>
      <Show when={props.plan.recommended.length > 0}>
        <Card
          labelledBy="recommended-steps"
          title={t("firstSteps.recommended")}
          description={props.plan.canSell ? undefined : t("firstSteps.recommendedDesc")}
          padding="none"
        >
          <Steps steps={props.plan.recommended} next={props.plan.next} />
        </Card>
      </Show>
    </>
  );
}

function StartOffer() {
  const usage = useAiUsage();
  return (
    <Show when={usage.data && !whyWithoutAi(usage.data)}>
      <Card labelledBy="start-offer" title={t("shopStart.title")}>
        <div class="flex flex-wrap items-center gap-x-4 gap-y-3">
          <p class="min-w-0 flex-1 basis-60 text-sm text-pretty">{t("shopStart.offer")}</p>
          <A href="/start" class={buttonClass({}, "max-sm:w-full")}>
            <Icon name="flow-ai" />
            {t("shopStart.open")}
          </A>
        </div>
      </Card>
    </Show>
  );
}

function CanSell(props: { plan: Plan }) {
  return (
    <Card>
      <div class="flex flex-wrap items-center gap-x-4 gap-y-3">
        <Icon name="check-circle" size={24} class="shrink-0 text-success-600" />
        <p class="min-w-0 flex-1 basis-60 font-semibold text-heading">{t("firstSteps.canSell")}</p>
        <Show when={props.plan.shopUrl}>
          {(address) => (
            <a
              href={address()}
              target="_blank"
              rel="noopener"
              class={buttonClass(
                { variant: props.plan.next ? "default" : "confirm" },
                "max-sm:w-full",
              )}
            >
              <Icon name="external-link" />
              {t("themes.viewShop")}
            </a>
          )}
        </Show>
      </div>
    </Card>
  );
}

function Steps(props: { steps: PlannedStep[]; next: OpenStep | undefined; numbered?: boolean }) {
  const numberOf = (index: number) => (props.numbered ? index + 1 : undefined);
  return (
    <ol class="divide-y divide-border">
      <For each={props.steps}>
        {(step, i) => (
          <Switch>
            <Match when={step.done}>
              <li class="flex min-h-row items-center gap-4 px-4 py-2.5 text-sm text-muted-foreground sm:px-5">
                <span class="grid size-8 shrink-0 place-items-center">
                  <Icon name="check-circle" size={20} class="text-success-600" />
                </span>
                <span>
                  {t(`firstSteps.kind.${step.kind}`)}
                  <span class="sr-only">: {t("firstSteps.done")}</span>
                </span>
              </li>
            </Match>
            <Match when={step === props.next && props.next}>
              {(next) => <NextStep step={next()} number={numberOf(i())} />}
            </Match>
            <Match when={!step.done && step}>
              {(later) => <LaterStep step={later()} number={numberOf(i())} />}
            </Match>
          </Switch>
        )}
      </For>
    </ol>
  );
}

function StepLink(props: { step: OpenStep; class: string; children: JSX.Element }) {
  return (
    <Show
      when={props.step.gap === "test_order"}
      fallback={
        <A href={props.step.href} class={props.class}>
          {props.children}
        </A>
      }
    >
      <a href={props.step.href} target="_blank" rel="noopener" class={props.class}>
        {props.children}
      </a>
    </Show>
  );
}

function Mark(props: { number: number | undefined; next?: boolean }) {
  return (
    <span
      aria-hidden="true"
      class="figures grid size-8 shrink-0 place-items-center rounded-full text-sm font-bold"
      classList={{
        "bg-turn text-turn-foreground": Boolean(props.number && props.next),
        "bg-subtle text-muted-foreground": Boolean(props.number && !props.next),
      }}
    >
      <Show
        when={props.number}
        fallback={
          <span
            class="size-5 rounded-full border-2"
            classList={{
              "border-accent-600": props.next,
              "border-border-strong": !props.next,
            }}
          />
        }
      >
        {props.number}
      </Show>
    </span>
  );
}

const needOf = (step: OpenStep) =>
  step.need === "recommended" ? undefined : t(`firstSteps.need.${step.need}`);

function NextStep(props: { step: OpenStep; number: number | undefined }) {
  return (
    <li
      aria-current="step"
      class="flex flex-wrap items-center gap-4 px-4 py-5 sm:flex-nowrap sm:px-5"
    >
      <span class="self-start">
        <Mark number={props.number} next />
      </span>
      <div class="flex min-w-0 flex-1 flex-col gap-1">
        <h3 class="text-lg font-bold text-balance text-heading">
          {t(`firstSteps.kind.${props.step.kind}`)}
        </h3>
        <p class="max-w-prose text-sm text-pretty">
          {t(`firstSteps.why.${props.step.gap}`)}{" "}
          <Show when={props.step.market}>
            {(market) => t("firstSteps.market", { market: market() })}
          </Show>
        </p>
        <Show when={needOf(props.step)}>
          {(need) => <p class="text-xs text-muted-foreground">{need()}</p>}
        </Show>
      </div>
      <StepLink step={props.step} class={buttonClass({ variant: "confirm" }, "max-sm:w-full")}>
        {t(`firstSteps.do.${props.step.gap}`)}
      </StepLink>
    </li>
  );
}

function LaterStep(props: { step: OpenStep; number: number | undefined }) {
  return (
    <li>
      <StepLink
        step={props.step}
        class="flex min-h-row items-center gap-4 px-4 py-2.5 text-sm -outline-offset-3 hover:bg-subtle sm:px-5"
      >
        <Mark number={props.number} />
        <span class="flex min-w-0 flex-1 flex-wrap items-baseline justify-between gap-x-4">
          <span class="font-semibold text-heading">{t(`firstSteps.kind.${props.step.kind}`)}</span>
          <Show when={needOf(props.step)}>
            {(need) => <span class="text-xs text-muted-foreground">{need()}</span>}
          </Show>
        </span>
        <Icon name="chevron-right" class="shrink-0 text-muted-foreground" />
      </StepLink>
    </li>
  );
}
