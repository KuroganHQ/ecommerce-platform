import { Alert, Card, Collapse, linkClass } from "@platform/ui";
import { A } from "@solidjs/router";
import { For, Show } from "solid-js";
import { formatDateTime, locale, say, t } from "../../i18n/index.ts";
import { formatNumber, formatPercent } from "../../lib/analytics.ts";
import type { Schemas } from "../../lib/api.ts";
import {
  changeMessage,
  flooredChance,
  HERO_FIELDS,
  perThousand,
  promotable,
  stopMessage,
} from "../../lib/experiments.ts";
import { useLook } from "../../lib/queries.ts";
import { HomeChange } from "../home/HomeChange.tsx";
import { Th, tableClass, tdClass } from "../Page.tsx";
import { LookChange } from "../theme/LookChange.tsx";
import { SIDES } from "./Versions.tsx";

type Experiment = Schemas["Experiment"];
type Detail = Schemas["ExperimentDetail"];
type Arm = Schemas["ArmReadout"];

const SMALLEST_SHOWN_LOSS = 0.0001;
export const HERO_LABEL = {
  title: "experiments.form.heroTitle",
  subtitle: "experiments.form.heroSubtitle",
  cta: "experiments.form.heroCta",
} as const;

export const localeName = (code: string) => {
  const name = new Intl.DisplayNames([locale()], { type: "language" }).of(code) ?? code;
  return name.charAt(0).toLocaleUpperCase(locale()) + name.slice(1);
};
const heroOf = (c: Schemas["ExperimentChange"]) => (c.kind === "hero" ? c.hero : undefined);

export function ChangeView(props: {
  experiment: Experiment;
  now: Schemas["HeroCopy"] | undefined;
}) {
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

const num = (n: number) => formatNumber(n, locale());
const loss = (a: Arm) => perThousand(a.expected_loss, locale());
const ROWS = [
  ["assigned", (a: Arm) => num(a.assigned)],
  ["counted", (a: Arm) => num(a.subjects)],
  ["buyers", (a: Arm) => num(a.converters)],
  [
    "rate",
    (a: Arm) => (a.conversion_rate == null ? "—" : formatPercent(a.conversion_rate, locale())),
  ],
  ["best", (a: Arm) => (a.subjects ? flooredChance(a.p_best, locale()) : "—")],
] as const;

function Numbers(props: { detail: Detail; readout: Schemas["Readout"] }) {
  const r = () => props.readout;
  return (
    <div class="flex flex-col gap-3">
      <p class="text-sm text-muted-foreground">
        {t("experiments.readout.asOf", { date: formatDateTime(r().as_of) })}{" "}
        {t("experiments.readout.countedHint")}
      </p>
      <Show when={props.detail.experiment.status === "running"}>
        <p class="text-sm font-semibold text-heading">{t("experiments.readout.preliminary")}</p>
      </Show>
      <div class="overflow-hidden rounded-md border border-border">
        <table class={tableClass}>
          <caption class="sr-only">{t("experiments.readout.caption")}</caption>
          <thead>
            <tr>
              <Th srOnly>{t("experiments.readout.measure")}</Th>
              <For each={SIDES}>
                {(side) => <Th class="text-right">{t(`experiments.versions.short.${side}`)}</Th>}
              </For>
            </tr>
          </thead>
          <tbody>
            <For each={ROWS}>
              {([key, value]) => (
                <tr>
                  <th scope="row" class={`${tdClass} text-left font-normal`}>
                    {t(`experiments.readout.columns.${key}`)}
                  </th>
                  <For each={SIDES}>
                    {(side) => (
                      <td class={`${tdClass} figures text-right text-heading`}>
                        {value(r()[side])}
                      </td>
                    )}
                  </For>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </div>
      <Show when={promotable(props.detail.experiment) && r().variant.subjects}>
        <div class="flex flex-col gap-1 text-sm">
          <p class="font-semibold text-heading">
            {t("experiments.readout.risk")}:{" "}
            {r().variant.expected_loss < SMALLEST_SHOWN_LOSS
              ? t("experiments.readout.riskNone")
              : t("experiments.readout.riskValue", { loss: loss(r().variant) })}
          </p>
          <p class="text-muted-foreground">{t("experiments.readout.riskWhy")}</p>
          <p class="figures text-muted-foreground">
            {t("experiments.readout.riskMethod", {
              control: loss(r().control),
              variant: loss(r().variant),
            })}
          </p>
        </div>
      </Show>
    </div>
  );
}

export function Details(props: { detail: Detail }) {
  const e = () => props.detail.experiment;
  return (
    <Card aria-label={t("experiments.details")}>
      <Collapse summary={t("experiments.details")}>
        <div class="flex flex-col gap-6 pt-2 max-sm:-ml-6">
          <Show when={props.detail.readout}>
            {(r) => <Numbers detail={props.detail} readout={r()} />}
          </Show>
          <section aria-labelledby="experiment-change-h" class="flex flex-col gap-3">
            <h2 id="experiment-change-h" class="text-sm font-semibold text-heading">
              {t("experiments.changeTitle")}
            </h2>
            <ChangeView
              experiment={e()}
              now={e().promoted_at ? undefined : (props.detail.hero_now ?? undefined)}
            />
            <Show when={e().change.kind === "component" && promotable(e())}>
              <Alert tone="info">{t("experiments.actions.componentNote")}</Alert>
            </Show>
          </section>
          <div class="flex flex-col gap-1 text-sm text-foreground">
            <Show when={stopMessage(e(), locale())}>{(m) => <p>{say(m())}</p>}</Show>
            <Show when={e().stop_reason !== "promoted" && e().promoted_at}>
              {(at) => <p>{t("experiments.promotedOn", { date: formatDateTime(at()) })}</p>}
            </Show>
            <p class="text-muted-foreground wrap-anywhere">
              {t("experiments.name", { name: e().name, version: String(e().version) })}
            </p>
          </div>
        </div>
      </Collapse>
    </Card>
  );
}
