import {
  Alert,
  Badge,
  Button,
  Card,
  Collapse,
  controlClass,
  EmptyState,
  FormGroup,
  linkClass,
  SelectField,
  type Tone,
} from "@platform/ui";
import { A, useSearchParams } from "@solidjs/router";
import { createQuery } from "@tanstack/solid-query";
import {
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  For,
  type JSX,
  on,
  Show,
} from "solid-js";
import { DateInput } from "../components/DateInput.tsx";
import { Jumps } from "../components/Jumps.tsx";
import { NextSteps } from "../components/NextSteps.tsx";
import { useHashTarget } from "../components/order/shared.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { locale, t } from "../i18n/index.ts";
import {
  changeOf,
  type DayRange,
  type DayValue,
  dailySeries,
  formatChange,
  formatNumber,
  formatPercent,
  formatVital,
  longerRange,
  type Measure,
  niceMax,
  PRESETS,
  rateDigits,
  resolveRange,
  salesMeasures,
  templateLabel,
  type VitalRating,
  validRange,
  visitMeasures,
  vitalRating,
} from "../lib/analytics.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { formatMoney } from "../lib/money.ts";
import { useMarkets } from "../lib/queries.ts";

type Dashboard = Schemas["Dashboard"];

const str = (v: string | string[] | undefined) => (Array.isArray(v) ? v[0] : v) ?? "";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const STEPS = ["sessions", "view_item", "add_to_cart", "begin_checkout", "purchase"] as const;
const METRICS = ["LCP", "INP", "CLS"] as const;
const RATING_TONE: Record<VitalRating, Tone> = {
  good: "success",
  needsImprovement: "warning",
  poor: "error",
};

const num = (n: number) => formatNumber(n, locale());
const pct = (n: number, digits?: number) => formatPercent(n, locale(), digits);
const money = (minor: number, currency: string) => formatMoney(minor, currency, locale());
const day = (iso: string) =>
  new Intl.DateTimeFormat(locale(), { day: "numeric", month: "short", timeZone: "UTC" }).format(
    new Date(`${iso}T00:00:00Z`),
  );

const dates = ({ from, to }: DayRange) =>
  new Intl.DateTimeFormat(locale(), { dateStyle: "medium", timeZone: "UTC" }).formatRange(
    new Date(`${from}T00:00:00Z`),
    new Date(`${to}T00:00:00Z`),
  );

function stepLabel(step: string): string {
  const known = STEPS.find((s) => s === step);
  return known ? t(`dashboard.funnelSteps.${known}`) : step;
}

function isEmpty(d: Dashboard): boolean {
  return (
    salesMeasures(d.sales, d.previous.sales).length === 0 &&
    !visitMeasures(d.traffic, d.previous) &&
    d.top_searches.length === 0 &&
    d.zero_result_searches.length === 0 &&
    d.web_vitals.length === 0
  );
}

export default function DashboardPage() {
  const { current } = useMembership();
  const markets = useMarkets();
  const [params, setParams] = useSearchParams();
  const range = createMemo(() =>
    resolveRange({ range: str(params.range), from: str(params.from), to: str(params.to) }),
  );
  const market = () => (UUID.test(str(params.market)) ? str(params.market) : undefined);

  const dashboard = createQuery(() => ({
    queryKey: tenantKey("analytics", range().from, range().to, market() ?? ""),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/analytics/dashboard", {
          params: {
            header: tenantHeader(),
            query: { from: range().from, to: range().to, market_id: market() },
          },
        }),
      ),
  }));

  useHashTarget(() => dashboard.data);

  return (
    <Show when={current()}>
      <PageHeader title={t("dashboard.title")} description={t("dashboard.lead")} />
      <Filters
        range={range()}
        market={market() ?? ""}
        markets={markets.data?.items ?? []}
        onPreset={(p) => setParams({ range: p, from: undefined, to: undefined })}
        onCustom={(from, to) => setParams({ range: undefined, from, to })}
        onMarket={(id) => setParams({ market: id || undefined })}
      />
      <QueryState query={dashboard}>
        {(d) => (
          <>
            <p class="-mt-2 mb-4 text-sm text-muted-foreground">
              {t("dashboard.periods", { now: dates(d), before: dates(d.previous) })}
            </p>
            <Show
              when={!isEmpty(d)}
              fallback={
                <EmptyDashboard
                  longer={longerRange(range())}
                  onLonger={(next) =>
                    setParams({ range: undefined, from: undefined, to: undefined, ...next })
                  }
                />
              }
            >
              <Overview data={d} />
            </Show>
          </>
        )}
      </QueryState>
    </Show>
  );
}

function Filters(props: {
  range: { preset: number | null; from: string; to: string };
  market: string;
  markets: readonly Schemas["Market"][];
  onPreset: (preset: string) => void;
  onCustom: (from: string, to: string) => void;
  onMarket: (id: string) => void;
}) {
  const [from, setFrom] = createSignal(props.range.from);
  const [to, setTo] = createSignal(props.range.to);
  // The URL is the source of truth: follow it when it changes (preset, back button).
  createEffect(
    on(
      () => [props.range.from, props.range.to],
      ([f, tt]) => {
        setFrom(f ?? "");
        setTo(tt ?? "");
      },
    ),
  );
  const invalid = () => !validRange(from(), to());
  const edit = (f: string, tt: string) => {
    setFrom(f);
    setTo(tt);
    if (validRange(f, tt)) props.onCustom(f, tt);
  };

  return (
    <fieldset class="mb-4 flex min-w-0 flex-wrap items-start gap-x-3 gap-y-2">
      <legend class="sr-only">{t("dashboard.filters")}</legend>
      <SelectField
        class="w-44"
        label={t("dashboard.period")}
        value={props.range.preset === null ? "custom" : String(props.range.preset)}
        options={[
          ...PRESETS.map((p) => ({ value: String(p), label: t(`dashboard.last${p}`) })),
          { value: "custom", label: t("dashboard.custom") },
        ]}
        onChange={(v) =>
          v === "custom" ? props.onCustom(props.range.from, props.range.to) : props.onPreset(v)
        }
      />
      <Show when={props.range.preset === null}>
        <DateInput
          label={t("dashboard.from")}
          value={from()}
          max={to()}
          required
          errorId={invalid() ? "range-error" : undefined}
          onChange={(v) => edit(v, to())}
        />
        <DateInput
          label={t("dashboard.to")}
          value={to()}
          min={from()}
          required
          errorId={invalid() ? "range-error" : undefined}
          onChange={(v) => edit(from(), v)}
        />
      </Show>
      <SelectField
        class="w-56"
        label={t("dashboard.market")}
        value={props.market}
        options={[
          { value: "", label: t("dashboard.allMarkets") },
          ...props.markets.map((mk) => ({ value: mk.id, label: `${mk.name} (${mk.currency})` })),
        ]}
        onChange={props.onMarket}
      />
      <div class="flex w-full flex-col gap-2">
        <Show when={props.range.preset === null && invalid()}>
          <div id="range-error" class="max-w-xl">
            <Alert tone="error">{t("errors.invalid_range")}</Alert>
          </div>
        </Show>
      </div>
    </fieldset>
  );
}

function EmptyDashboard(props: {
  longer: ReturnType<typeof longerRange>;
  onLonger: (range: NonNullable<ReturnType<typeof longerRange>>) => void;
}) {
  const todo = createQuery(() => ({
    queryKey: tenantKey("todo"),
    queryFn: () => unwrap(api.GET("/admin/v1/todo", { params: { header: tenantHeader() } })),
  }));
  const newShop = () => Boolean(todo.data?.new_shop);
  return (
    <div class="grid items-start gap-4" classList={{ "@4xl:grid-cols-2": newShop() }}>
      <Card>
        <EmptyState
          icon="list-task"
          title={t("dashboard.emptyTitle")}
          description={t("dashboard.emptyDesc")}
          action={
            <Show when={props.longer}>
              {(longer) => (
                <Button
                  variant={newShop() ? "default" : "confirm"}
                  onClick={() => props.onLonger(longer())}
                >
                  {t("dashboard.longerPeriod")}
                </Button>
              )}
            </Show>
          }
        />
      </Card>
      <Show when={newShop()}>
        <NextSteps />
      </Show>
    </div>
  );
}

/** A dashboard panel: a Pajamas card that is also a named region (its title labels it). */
function Panel(props: {
  id: string;
  title: string;
  description?: string;
  actions?: JSX.Element;
  padding?: "none" | "normal";
  class?: string;
  children: JSX.Element;
}) {
  return (
    <Card
      labelledBy={props.id}
      class={props.class}
      title={props.title}
      description={props.description}
      actions={props.actions}
      padding={props.padding}
    >
      {props.children}
    </Card>
  );
}

function Stat(props: {
  label: string;
  measure: Measure;
  format: (n: number) => string;
  missingBefore?: string;
  changeDigits?: number;
}) {
  const change = () => changeOf(props.measure);
  const before = () => {
    const value = props.measure.before;
    return value == null
      ? props.missingBefore
      : t("dashboard.before", { value: props.format(value) });
  };
  return (
    <div class="flex min-w-0 flex-col gap-1">
      <dt class="text-sm text-muted-foreground">{props.label}</dt>
      <dd class="figures text-xl font-semibold tracking-tight whitespace-nowrap text-heading">
        {props.measure.now === null ? "—" : props.format(props.measure.now)}
      </dd>
      <Show when={props.measure.before !== undefined}>
        <dd class="figures text-xs text-muted-foreground">
          <Show when={change() !== null}>
            <span
              class="font-semibold"
              classList={{
                "text-success-700": (change() ?? 0) > 0,
                "text-error-700": (change() ?? 0) < 0,
              }}
            >
              {formatChange(change() ?? 0, locale(), props.changeDigits)}
            </span>{" "}
          </Show>
          {before()}
        </dd>
      </Show>
    </div>
  );
}

const statGrid =
  "grid grid-cols-2 gap-x-6 gap-y-4 max-sm:[&>:first-child]:col-span-2 sm:grid-cols-[repeat(3,auto)]";

function Overview(props: { data: Dashboard }) {
  const d = () => props.data;
  const series = createMemo(() => dailySeries(d().daily_sales, d().from, d().to));
  const [metric, setMetric] = createSignal<"revenue" | "orders">("revenue");
  const ordersByDay = createMemo<DayValue[]>(() =>
    (series()[0]?.days ?? []).map((day, i) => ({
      date: day.date,
      revenue_minor: 0,
      orders: series().reduce((sum, s) => sum + (s.days[i]?.orders ?? 0), 0),
    })),
  );
  const funnelTop = () => d().traffic.funnel[0]?.sessions ?? 0;
  const sales = () => salesMeasures(d().sales, d().previous.sales);
  const visits = () => visitMeasures(d().traffic, d().previous);
  const visited = () => d().traffic.page_requests > 0 || d().traffic.consented_sessions > 0;
  const counted = () => d().traffic.consented_sessions > 0;
  const visitsHint = () => {
    if (!visited() && d().sales.length) return t("dashboard.noTrafficButOrders");
    if (!visited()) return t("dashboard.noTraffic");
    return t(counted() ? "dashboard.consentHint" : "dashboard.noConsent");
  };
  const markets = useMarkets();
  const soldIn = createMemo(() => [...new Set(d().top_products.map((p) => p.currency))].sort());
  const marketsOf = (currency: string) =>
    (markets.data?.items ?? []).filter((m) => m.currency === currency).map((m) => m.name);
  const absent = () =>
    [
      !d().top_searches.length && t("dashboard.topSearches"),
      !d().zero_result_searches.length && t("dashboard.zeroSearches"),
      visited() && !d().web_vitals.length && t("dashboard.webVitals"),
    ].filter((x): x is string => Boolean(x));
  const templates = () => [...d().traffic.by_template].sort((a, b) => b.requests - a.requests);
  const parts = () => [
    { headingId: "traffic", label: t("dashboard.traffic") },
    ...(series().length ? [{ headingId: "over-time", label: t("dashboard.overTime") }] : []),
    { headingId: "top-products", label: t("dashboard.topProducts") },
    ...(counted() ? [{ headingId: "funnel", label: t("dashboard.funnelTitle") }] : []),
    ...(d().top_searches.length
      ? [{ headingId: "top-searches", label: t("dashboard.topSearches") }]
      : []),
    ...(d().web_vitals.length
      ? [{ headingId: "web-vitals", label: t("dashboard.webVitals") }]
      : []),
  ];

  return (
    <>
      <Jumps label={t("dashboard.parts")} to={parts()} />
      <div class="flex flex-col gap-4">
        <div class="grid items-start gap-4 @4xl:grid-cols-2">
          <Panel
            id="sales"
            title={t("dashboard.sales")}
            description={sales().length > 1 ? t("dashboard.perCurrency") : undefined}
          >
            <Show
              when={sales().length > 0}
              fallback={<p class="text-sm text-muted-foreground">{t("dashboard.nothing")}</p>}
            >
              <div class="flex flex-col divide-y divide-border">
                <For each={sales()}>
                  {(s) => (
                    <div class="flex flex-col gap-2 py-4 first:pt-0 last:pb-0">
                      <Show when={sales().length > 1}>
                        <p class="col-label">{s.currency}</p>
                      </Show>
                      <dl class={statGrid}>
                        <Stat
                          label={t("dashboard.revenue")}
                          measure={s.revenue}
                          format={(n) => money(n, s.currency)}
                        />
                        <Stat label={t("dashboard.orders")} measure={s.orders} format={num} />
                        <Stat
                          label={t("dashboard.aov")}
                          measure={s.average}
                          format={(n) => money(n, s.currency)}
                          missingBefore={t("dashboard.noOrdersBefore")}
                        />
                      </dl>
                    </div>
                  )}
                </For>
              </div>
              <Show when={sales()[0]?.orders.before === undefined}>
                <p class="mt-4 text-xs text-muted-foreground">{t("dashboard.nothingSoldBefore")}</p>
              </Show>
            </Show>
          </Panel>

          <Panel id="traffic" title={t("dashboard.traffic")}>
            <Show when={visits()}>
              {(v) => (
                <>
                  <dl class={statGrid}>
                    <Stat label={t("dashboard.pageRequests")} measure={v().pages} format={num} />
                    <Stat
                      label={t("dashboard.consentedSessions")}
                      measure={v().visits}
                      format={num}
                    />
                    <Stat
                      label={t("dashboard.conversionRate")}
                      measure={v().conversion}
                      format={(n) => pct(n, rateDigits(v().conversion, locale()))}
                      changeDigits={1}
                      missingBefore={t("dashboard.noVisitsBefore")}
                    />
                  </dl>
                  <Show when={v().pages.before === undefined}>
                    <p class="mt-4 text-xs text-muted-foreground">
                      {t("dashboard.nobodyCameBefore")}
                    </p>
                  </Show>
                </>
              )}
            </Show>
            <p class="text-xs text-muted-foreground not-first:mt-4">{visitsHint()}</p>
          </Panel>
        </div>

        <Show when={series().length > 0}>
          <Panel
            id="over-time"
            title={t("dashboard.overTime")}
            actions={
              <SelectField
                class="w-44"
                hideLabel
                label={t("dashboard.metric")}
                value={metric()}
                options={[
                  { value: "revenue", label: t("dashboard.revenue") },
                  { value: "orders", label: t("dashboard.orders") },
                ]}
                onChange={(v) => setMetric(v === "orders" ? "orders" : "revenue")}
              />
            }
          >
            <Show
              when={metric() === "revenue"}
              fallback={
                <ColumnChart
                  title={t("dashboard.ordersDaily")}
                  days={ordersByDay()}
                  value={(x) => x.orders}
                  format={num}
                />
              }
            >
              <div class="grid gap-6 @4xl:grid-cols-2">
                <For each={series()}>
                  {(s) => (
                    <ColumnChart
                      title={t("dashboard.revenueDaily", { currency: s.currency })}
                      days={s.days}
                      value={(x) => x.revenue_minor}
                      format={(n) => money(n, s.currency)}
                    />
                  )}
                </For>
              </div>
            </Show>
          </Panel>
        </Show>

        <Panel
          id="top-products"
          title={t("dashboard.topProducts")}
          padding={d().top_products.length > 0 ? "none" : "normal"}
        >
          <Show
            when={d().top_products.length > 0}
            fallback={<p class="text-sm text-muted-foreground">{t("dashboard.nothing")}</p>}
          >
            <div class="overflow-x-auto">
              <table class={tableClass} aria-labelledby="top-products">
                <thead>
                  <tr>
                    <Th>{t("dashboard.product")}</Th>
                    <Th class="text-right">{t("dashboard.units")}</Th>
                    <Th class="text-right">{t("dashboard.revenue")}</Th>
                  </tr>
                </thead>
                <For each={soldIn()}>
                  {(currency) => (
                    <tbody>
                      <Show when={soldIn().length > 1}>
                        <tr>
                          <th
                            scope="rowgroup"
                            colspan="3"
                            class={`${tdClass} bg-subtle text-left font-semibold text-heading`}
                          >
                            {[currency, marketsOf(currency).join(", ")].filter(Boolean).join(" · ")}
                          </th>
                        </tr>
                      </Show>
                      <For each={d().top_products.filter((p) => p.currency === currency)}>
                        {(p) => (
                          <tr class="hover:bg-subtle">
                            <td class={tdClass}>
                              <Show when={p.product_id} fallback={p.name}>
                                {(id) => (
                                  <A
                                    href={`/products/${id()}`}
                                    class="font-semibold text-heading hover:text-accent-700 hover:underline"
                                  >
                                    {p.name}
                                  </A>
                                )}
                              </Show>
                            </td>
                            <td class={`${tdClass} figures text-right`}>{num(p.units)}</td>
                            <td class={`${tdClass} figures text-right whitespace-nowrap`}>
                              {money(p.revenue_minor, p.currency)}
                            </td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  )}
                </For>
              </table>
            </div>
          </Show>
        </Panel>

        <Show when={visited()}>
          <div class="grid items-start gap-4 @4xl:grid-cols-2">
            <Show when={counted()}>
              <Panel
                id="funnel"
                title={t("dashboard.funnelTitle")}
                description={t("dashboard.funnelDesc")}
              >
                <BarList
                  ordered
                  label={t("dashboard.funnelTitle")}
                  items={d().traffic.funnel.map((f) => ({
                    label: stepLabel(f.step),
                    value: f.sessions,
                    note:
                      funnelTop() > 0
                        ? t("dashboard.funnelShare", { share: pct(f.sessions / funnelTop()) })
                        : undefined,
                  }))}
                />
              </Panel>
            </Show>
            <Show when={templates().length > 0}>
              <Panel id="by-template" title={t("dashboard.byTemplate")}>
                <BarList
                  label={t("dashboard.byTemplate")}
                  items={templates().map((r) => ({
                    label: templateLabel(r.template, t),
                    value: r.requests,
                  }))}
                />
              </Panel>
            </Show>
          </div>
        </Show>

        <div class="grid items-start gap-4 @4xl:grid-cols-2 empty:hidden">
          <Show when={d().top_searches.length}>
            <Panel
              id="top-searches"
              title={t("dashboard.topSearches")}
              description={t("dashboard.searchDates", { dates: dates(d()) })}
              padding="none"
            >
              <SearchTable id="top-searches" rows={d().top_searches} />
            </Panel>
          </Show>
          <Show when={d().zero_result_searches.length}>
            <Panel
              id="zero-searches"
              title={t("dashboard.zeroSearches")}
              description={t("dashboard.searchDates", { dates: dates(d()) })}
              padding="none"
              actions={
                <A href="/settings/search" class={`text-sm ${linkClass}`}>
                  {t("dashboard.addSynonyms")}
                </A>
              }
            >
              <SearchTable id="zero-searches" rows={d().zero_result_searches} />
            </Panel>
          </Show>
        </div>

        <Show when={d().web_vitals.length}>
          <Panel
            id="web-vitals"
            title={t("dashboard.webVitals")}
            description={t("dashboard.webVitalsDesc")}
            padding="none"
          >
            <VitalsList rows={d().web_vitals} />
          </Panel>
        </Show>
        <Show when={absent().length}>
          <p class="text-xs text-muted-foreground">
            {t("dashboard.absent", { list: absent().join(", ") })}
          </p>
        </Show>
      </div>
    </>
  );
}

/**
 * One series of daily columns (single hue, one axis). The chart is an image with a text summary;
 * the exact values are in the table under it.
 * ponytail: one column per day; bucket by week if ranges near 366 days need to be readable.
 */
function ColumnChart(props: {
  title: string;
  days: readonly DayValue[];
  value: (d: DayValue) => number;
  format: (n: number) => string;
}) {
  const values = () => props.days.map(props.value);
  const max = () => niceMax(Math.max(0, ...values()));
  const peak = () => {
    const v = values();
    const i = v.indexOf(Math.max(...v));
    return props.days[i];
  };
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
  const tick = "figures text-[0.6875rem] leading-none text-faint-foreground";

  return (
    <figure class="flex min-w-0 flex-col gap-2">
      <figcaption class="text-sm font-semibold text-heading">{props.title}</figcaption>
      <div role="img" aria-label={summary()} class="grid grid-cols-[auto_1fr] gap-x-2">
        <div class={`${tick} flex h-40 flex-col justify-between text-right`} aria-hidden="true">
          <span>{props.format(max())}</span>
          <span>{props.format(max() / 2)}</span>
          <span>{props.format(0)}</span>
        </div>
        <div class="relative h-40 border-b border-border-strong" aria-hidden="true">
          <div class="absolute inset-x-0 top-0 border-t border-border" />
          <div class="absolute inset-x-0 top-1/2 border-t border-border" />
          <div
            class="absolute inset-0 flex items-end"
            classList={{ "gap-0.5": props.days.length <= 60, "gap-px": props.days.length > 60 }}
          >
            <For each={props.days}>
              {(d) => (
                <div class="flex h-full min-w-0 flex-1 items-end justify-center">
                  <div
                    class="w-full max-w-6 rounded-t-sm bg-accent-600"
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
                    <td class={`${tdClass} figures text-right`}>{props.format(props.value(d))}</td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </section>
      </Collapse>
    </figure>
  );
}

const bars = "grid grid-cols-[minmax(6rem,11rem)_1fr_auto] gap-x-3 gap-y-2";

/** Horizontal bars with their values as text (the bars only repeat the numbers). */
function BarList(props: {
  label: string;
  ordered?: boolean;
  items: readonly { label: string; value: number; note?: string }[];
}) {
  const max = () => Math.max(1, ...props.items.map((i) => i.value));
  const rows = () => (
    <For each={props.items}>
      {(item) => (
        <li class="col-span-3 grid grid-cols-subgrid items-center text-sm">
          <span class="truncate" title={item.label}>
            {item.label}
          </span>
          <span class="h-2 rounded-full bg-subtle" aria-hidden="true">
            <span
              class="block h-full rounded-full bg-accent-600"
              style={{ width: `${(item.value / max()) * 100}%` }}
            />
          </span>
          <span class="text-right whitespace-nowrap">
            <span class="figures">{num(item.value)}</span>
            <Show when={item.note}>
              <span class="ml-2 text-xs text-muted-foreground">{item.note}</span>
            </Show>
          </span>
        </li>
      )}
    </For>
  );
  return (
    <Show
      when={props.ordered}
      fallback={
        <ul aria-label={props.label} class={bars}>
          {rows()}
        </ul>
      }
    >
      <ol aria-label={props.label} class={bars}>
        {rows()}
      </ol>
    </Show>
  );
}

function SearchTable(props: { id: string; rows: readonly Schemas["QueryCount"][] }) {
  return (
    <table class={tableClass} aria-labelledby={props.id}>
      <thead>
        <tr>
          <Th>{t("dashboard.query")}</Th>
          <Th class="text-right">{t("dashboard.count")}</Th>
        </tr>
      </thead>
      <tbody>
        <For each={props.rows}>
          {(r) => (
            <tr>
              <td class={`${tdClass} break-all`}>{r.query}</td>
              <td class={`${tdClass} figures text-right`}>{num(r.count)}</td>
            </tr>
          )}
        </For>
      </tbody>
    </table>
  );
}

function VitalsList(props: { rows: readonly Schemas["VitalP75"][] }) {
  const pages = createMemo(() => [...new Set(props.rows.map((r) => r.template))]);
  const measured = (template: string, metric: string) =>
    props.rows.find((r) => r.template === template && r.metric === metric);
  return (
    <ul class="divide-y divide-border">
      <For each={pages()}>
        {(template) => (
          <li class="grid gap-x-4 gap-y-2 px-4 py-3 text-sm @2xl:grid-cols-4">
            <h3 class="font-semibold text-heading">{templateLabel(template, t)}</h3>
            <For each={METRICS}>
              {(metric) => (
                <Show when={measured(template, metric)}>
                  {(r) => (
                    <div class="flex flex-wrap items-center gap-x-2 gap-y-0.5">
                      <span class="w-full text-xs text-muted-foreground max-sm:w-40">
                        {t(`dashboard.vitals.${metric}`)}
                      </span>
                      <span class="figures">{formatVital(metric, r().p75, locale())}</span>
                      <Show when={vitalRating(metric, r().p75)}>
                        {(rating) => (
                          <Badge tone={RATING_TONE[rating()]}>
                            {t(`dashboard.ratings.${rating()}`)}
                          </Badge>
                        )}
                      </Show>
                    </div>
                  )}
                </Show>
              )}
            </For>
          </li>
        )}
      </For>
    </ul>
  );
}
