import { Collapse, Th, tableClass, tdClass } from "@platform/ui";
import { For, Show } from "solid-js";
import { locale, t } from "../i18n/index.ts";
import { type DayValue, niceMax, presetRange } from "../lib/analytics.ts";

const day = (iso: string) =>
  new Intl.DateTimeFormat(locale(), { day: "numeric", month: "short", timeZone: "UTC" }).format(
    new Date(`${iso}T00:00:00Z`),
  );

/**
 * One series of daily columns (single hue, today darker, one axis). The chart is an image with a
 * text summary; the exact values are in the table under it.
 * ponytail: one column per day; bucket by week if ranges near 366 days need to be readable.
 */
export function ColumnChart(props: {
  title: string;
  days: readonly DayValue[];
  value: (d: DayValue) => number;
  format: (n: number) => string;
  /** Leave out the table of values, when the page links to one. */
  withoutTable?: boolean;
}) {
  const today = presetRange(1).to;
  const values = () => props.days.map(props.value);
  const max = () => niceMax(Math.max(0, ...values()));
  const peak = () => {
    const v = values();
    const i = v.indexOf(Math.max(...v));
    return props.days[i];
  };
  const tickLabel = (n: number) => props.format(n).replace(/[.,]00(?!\d)/, "");
  const summary = () => {
    const p = peak();
    const first = props.days[0];
    const last = props.days[props.days.length - 1];
    if (!p || !first || !last) return props.title;
    return t("dashboard.chartSummary", {
      title: props.title,
      from: day(first.date),
      to: day(last.date),
      total: props.format(values().reduce((a, b) => a + b, 0)),
      max: props.format(props.value(p)),
      maxDate: day(p.date),
    });
  };
  const tick = "figures text-xs leading-none text-muted-foreground";

  return (
    <figure class="flex min-w-0 flex-col gap-2">
      <figcaption class="text-sm text-muted-foreground">{props.title}</figcaption>
      <div role="img" aria-label={summary()} class="grid grid-cols-[auto_1fr] gap-x-2">
        <div class={`${tick} flex h-44 flex-col justify-between text-right`} aria-hidden="true">
          <span>{tickLabel(max())}</span>
          <span>{tickLabel(max() / 2)}</span>
          <span>{tickLabel(0)}</span>
        </div>
        <div class="relative h-44 border-b border-border-strong" aria-hidden="true">
          <div class="absolute inset-x-0 top-0 border-t border-border" />
          <div class="absolute inset-x-0 top-1/2 border-t border-border" />
          <div
            class="absolute inset-0 flex items-end"
            classList={{
              "gap-0.5 sm:gap-1": props.days.length <= 60,
              "gap-px": props.days.length > 60,
            }}
          >
            <For each={props.days}>
              {(d) => (
                <div class="flex h-full min-w-0 flex-1 items-end justify-center">
                  <div
                    class="w-full max-w-6 rounded-sm hover:bg-accent-600"
                    classList={{
                      "bg-accent-600": d.date === today,
                      "bg-chart-bar": d.date !== today,
                    }}
                    style={{ height: `${(props.value(d) / max()) * 100}%` }}
                    title={`${day(d.date)}: ${props.format(props.value(d))}`}
                  />
                </div>
              )}
            </For>
          </div>
        </div>
        <div />
        <div class={`${tick} mt-1 flex justify-between`} aria-hidden="true">
          <span>{props.days[0] ? day(props.days[0].date) : ""}</span>
          <span>{props.days.at(-1) ? day(props.days.at(-1)?.date ?? "") : ""}</span>
        </div>
      </div>
      <Show when={!props.withoutTable}>
        <Collapse summary={t("dashboard.showTable")}>
          <section
            aria-label={props.title}
            // biome-ignore lint/a11y/noNoninteractiveTabindex: the scrollable region must be reachable by keyboard
            tabIndex={0}
            class="max-h-72 overflow-auto rounded-md border border-border"
          >
            <table class={tableClass}>
              <caption class="sr-only">{props.title}</caption>
              <thead>
                <tr>
                  <Th>{t("dashboard.date")}</Th>
                  <Th class="text-right">{props.title}</Th>
                </tr>
              </thead>
              <tbody>
                <For each={props.days}>
                  {(d) => (
                    <tr>
                      <td class={`${tdClass} figures`}>{day(d.date)}</td>
                      <td class={`${tdClass} figures text-right`}>
                        {props.format(props.value(d))}
                      </td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </section>
        </Collapse>
      </Show>
    </figure>
  );
}
