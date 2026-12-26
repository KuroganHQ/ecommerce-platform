import {
  Button,
  buttonClass,
  Card,
  ErrorState,
  Icon,
  linkClass,
  SegmentedControl,
  Skeleton,
} from "@platform/ui";
import { A, Navigate, useSearchParams } from "@solidjs/router";
import { createQuery } from "@tanstack/solid-query";
import { createMemo, createSignal, For, type JSX, Match, Show, Switch } from "solid-js";
import { ColumnChart } from "../components/ColumnChart.tsx";
import { NextSteps } from "../components/NextSteps.tsx";
import { lateText } from "../components/order/shared.tsx";
import { ProductThumb } from "../components/ProductThumb.tsx";
import { errorMessage, formatDay, locale, plural, t } from "../i18n/index.ts";
import {
  changeOf,
  dailySeries,
  formatNumber,
  formatPercent,
  type Measure,
  mainCurrency,
  presetRange,
  salesMeasures,
} from "../lib/analytics.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { formatMoney } from "../lib/money.ts";
import { useTodo } from "../lib/queries.ts";
import { greeting, type TodoRow, todoRows } from "../lib/todo.ts";

const num = (n: number) => formatNumber(n, locale());

const dateToday = () => {
  const text = new Intl.DateTimeFormat(locale(), {
    weekday: "long",
    day: "numeric",
    month: "long",
  }).format(new Date());
  return text.charAt(0).toLocaleUpperCase(locale()) + text.slice(1);
};

export default function Home() {
  const [params] = useSearchParams();
  const oldReportLink = () => params.range || params.from || params.to || params.market;
  return (
    <Show when={oldReportLink()} fallback={<Today />}>
      <Navigate href={({ location }) => `/analytics${location.search}`} />
    </Show>
  );
}

function Today() {
  const { access } = useMembership();
  const todo = useTodo({ refetchOnMount: "always" });
  const range = presetRange(30);
  const report = createQuery(() => ({
    queryKey: tenantKey("analytics", range.from, range.to, ""),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/analytics/dashboard", {
          params: { header: tenantHeader(), query: range },
        }),
      ),
    refetchOnMount: "always",
  }));
  const rows = () => (todo.data ? todoRows(todo.data, access()) : []);
  const newShop = () => !todo.isError && todo.data?.new_shop === true;
  const greet = () => {
    if (todo.isError || !todo.data) return t("home.greet");
    const waits = greeting(rows());
    if (waits) return plural(waits.text, waits.count);
    return t(newShop() ? "home.greet" : "home.greetNothing");
  };

  return (
    <>
      <header class="mb-5 flex flex-col gap-1">
        <h1 class="sr-only">{t("nav.home")}</h1>
        <p class="text-2xl font-bold tracking-tight text-balance text-heading">{greet()}</p>
        <p class="text-sm text-muted-foreground">{dateToday()}</p>
      </header>
      <div class="flex flex-col gap-5">
        <Show when={!newShop() || rows().length > 0}>
          <Todo waits={!todo.isError && rows().length > 0}>
            <Loaded query={todo} skeleton={<TodoSkeleton />}>
              {() => (
                <Show when={rows().length > 0} fallback={<Nothing />}>
                  <ul class="divide-y divide-border">
                    <For each={rows()}>
                      {(row, i) => (
                        <li>
                          <TodoLink row={row} first={i() === 0} />
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
              )}
            </Loaded>
          </Todo>
        </Show>
        <Show when={newShop()}>
          <NextSteps />
        </Show>
        <Sales query={report} />
      </div>
    </>
  );
}

function Todo(props: { waits: boolean; children: JSX.Element }) {
  return (
    <section
      aria-labelledby="todo"
      class="min-w-0"
      classList={{
        "rounded-[1.125rem] bg-turn p-1.5": props.waits,
        "overflow-hidden rounded-lg border border-border bg-background": !props.waits,
      }}
    >
      <h2
        id="todo"
        class="text-base font-bold"
        classList={{
          "px-3.5 pt-2 pb-3 text-turn-foreground": props.waits,
          "px-4 pt-4 pb-1 text-heading sm:px-5": !props.waits,
        }}
      >
        {t("home.todo")}
      </h2>
      <div
        class="has-[>[role=alert]]:p-4"
        classList={{ "overflow-hidden rounded-lg bg-background": props.waits }}
      >
        {props.children}
      </div>
    </section>
  );
}

const rowClass = "flex min-h-19 items-center gap-4 px-4 py-3.5";

const said = (detail: NonNullable<TodoRow["detail"]>) =>
  detail.late === undefined
    ? t(detail.text, { date: formatDay(detail.date) })
    : lateText(detail.late);

function TodoLink(props: { row: TodoRow; first: boolean }) {
  return (
    <A
      href={props.row.href}
      class={`${rowClass} group flex-wrap -outline-offset-3 hover:bg-subtle sm:flex-nowrap`}
    >
      <span class="grid size-11 shrink-0 place-items-center rounded-md bg-turn-50 text-turn-700">
        <Icon name={props.row.icon} size={20} />
      </span>
      <span class="flex min-w-0 flex-1 flex-col text-sm">
        <span class="figures text-base font-semibold text-heading">
          {plural(props.row.text, props.row.count)}
        </span>
        <Show when={props.row.detail}>
          {(detail) => (
            <span
              class={
                props.row.detail?.late === undefined ? "text-muted-foreground" : "text-error-700"
              }
            >
              {said(detail())}
            </span>
          )}
        </Show>
      </span>
      <span
        class={buttonClass(
          { variant: props.first ? "confirm" : "default" },
          props.first
            ? "group-hover:bg-primary-hover max-sm:w-full"
            : "group-hover:border-input max-sm:w-full",
        )}
      >
        {t(props.row.action)}
      </span>
    </A>
  );
}

function Nothing() {
  return (
    <p class="flex items-center gap-2.5 px-4 pt-1 pb-4 text-sm sm:px-5">
      <Icon name="check-circle" class="shrink-0 text-success-600" />
      {t("home.nothing")}
    </p>
  );
}

function TodoSkeleton() {
  return (
    <div class="divide-y divide-border">
      <For each={[0, 1, 2]}>
        {() => (
          <div class={rowClass}>
            <Skeleton lines={2} class="w-48" />
          </div>
        )}
      </For>
    </div>
  );
}

type Report = Schemas["Dashboard"];

function Sales(props: {
  query: { data: Report | undefined; isError: boolean; error: unknown; refetch: () => unknown };
}) {
  const [picked, setPicked] = createSignal<string>();
  const currencies = () => (props.query.data?.sales ?? []).map((s) => s.currency);
  const currency = () =>
    currencies().find((c) => c === picked()) ?? mainCurrency(props.query.data?.sales ?? []);
  const best = createMemo(() =>
    props.query.isError
      ? []
      : (props.query.data?.top_products ?? []).filter((p) => p.currency === currency()).slice(0, 5),
  );
  return (
    <div
      class="grid items-start gap-5"
      classList={{ "@4xl:grid-cols-[minmax(0,1.65fr)_minmax(0,1fr)]": best().length > 0 }}
    >
      <Card
        labelledBy="last-30-days"
        title={t("dashboard.last30")}
        actions={
          <A
            href="/analytics"
            class={`text-sm font-semibold max-md:-my-2.75 max-md:py-2.75 ${linkClass}`}
          >
            {t("home.fullReport")}
          </A>
        }
      >
        <Loaded query={props.query} skeleton={<StatsSkeleton />}>
          {(data) => (
            <div class="flex flex-col gap-5">
              <Stats data={data} />
              <Show when={currency()}>
                {(shown) => (
                  <div class="flex flex-col gap-3">
                    <Show when={currencies().length > 1}>
                      <SegmentedControl
                        label={t("priceLists.currency")}
                        hideLabel
                        options={currencies().map((c) => ({ value: c, label: c }))}
                        value={shown()}
                        onChange={setPicked}
                      />
                    </Show>
                    <ColumnChart
                      withoutTable
                      title={t("dashboard.revenueDaily", { currency: shown() })}
                      days={
                        dailySeries(data.daily_sales, data.from, data.to).find(
                          (s) => s.currency === shown(),
                        )?.days ?? []
                      }
                      value={(x) => x.revenue_minor}
                      format={(n) => formatMoney(n, shown(), locale())}
                    />
                  </div>
                )}
              </Show>
            </div>
          )}
        </Loaded>
      </Card>
      <Show when={best().length > 0}>
        <Card
          labelledBy="best-sellers"
          title={t("home.bestSellers")}
          description={
            currencies().length > 1 ? t("home.ordersIn", { currency: currency() ?? "" }) : undefined
          }
          padding="none"
        >
          <ol class="divide-y divide-border">
            <For each={best()}>{(product) => <BestSeller product={product} />}</For>
          </ol>
        </Card>
      </Show>
    </div>
  );
}

function BestSeller(props: { product: Report["top_products"][number] }) {
  return (
    <li class="relative flex min-h-row items-center gap-3 has-[a:hover]:bg-subtle px-4 py-2.5 text-sm sm:px-5">
      <ProductThumb image={props.product.image} />
      <span class="flex min-w-0 flex-1 flex-col">
        <Show
          when={props.product.product_id}
          fallback={<span class="font-semibold text-heading">{props.product.name}</span>}
        >
          {(id) => (
            <A
              href={`/products/${id()}`}
              class="font-semibold wrap-anywhere text-heading after:absolute after:inset-0 hover:text-accent-700 hover:underline"
            >
              {props.product.name}
            </A>
          )}
        </Show>
        <span class="figures text-xs text-muted-foreground">
          {formatMoney(props.product.revenue_minor, props.product.currency, locale())}
        </span>
      </span>
      <span class="figures font-semibold whitespace-nowrap text-heading">
        {t("home.pieces", { count: num(props.product.units) })}
      </span>
    </li>
  );
}

const statGrid = "flex flex-wrap gap-x-9 gap-y-4";

function Stats(props: { data: Report }) {
  const measures = () => salesMeasures(props.data.sales, props.data.previous.sales);
  const only = () => (measures().length === 1 ? measures()[0] : undefined);
  const orders = (): Measure => ({
    now: props.data.sales.reduce((sum, s) => sum + s.orders, 0),
    before: props.data.previous.sales.reduce((sum, s) => sum + s.orders, 0),
  });
  return (
    <dl class={statGrid}>
      <For each={measures()} fallback={<Stat label={t("dashboard.revenue")} value="—" />}>
        {(s) => (
          <Stat
            label={t("home.revenueIn", { currency: s.currency })}
            value={formatMoney(s.revenue.now ?? 0, s.currency, locale())}
            change={changeOf(s.revenue)}
          />
        )}
      </For>
      <Stat
        label={t("dashboard.orders")}
        value={num(orders().now ?? 0)}
        change={changeOf(orders())}
      />
      <Show when={only()}>
        {(s) => (
          <Stat
            label={t("dashboard.aov")}
            value={
              s().average.now === null
                ? "—"
                : formatMoney(s().average.now ?? 0, s().currency, locale())
            }
            change={changeOf(s().average)}
          />
        )}
      </Show>
    </dl>
  );
}

function Stat(props: { label: string; value: string; change?: number | null }) {
  const change = () => {
    const by = props.change;
    if (by == null) return undefined;
    const size = formatPercent(Math.abs(by), locale(), 0);
    if (Math.abs(by) < 0.005) return { text: t("home.same"), class: "text-muted-foreground" };
    return by > 0
      ? { text: t("home.more", { change: size }), class: "font-semibold text-success-700" }
      : { text: t("home.less", { change: size }), class: "font-semibold text-foreground" };
  };
  return (
    <div class="flex min-h-13 flex-col gap-0.5">
      <dt class="text-sm text-muted-foreground">{props.label}</dt>
      <dd class="text-[1.6875rem] leading-8.5 font-bold tracking-tight whitespace-nowrap text-heading">
        {props.value}
      </dd>
      <Show when={change()}>
        {(by) => <dd class={`figures text-xs ${by().class}`}>{by().text}</dd>}
      </Show>
    </div>
  );
}

function StatsSkeleton() {
  return (
    <div class={statGrid}>
      <For each={[0, 1, 2]}>
        {() => (
          <div class="min-h-13">
            <Skeleton lines={2} class="w-24 pt-1" />
          </div>
        )}
      </For>
    </div>
  );
}

function Loaded<T>(props: {
  query: { data: T | undefined; isError: boolean; error: unknown; refetch: () => unknown };
  skeleton: JSX.Element;
  children: (data: T) => JSX.Element;
}) {
  return (
    <Switch
      fallback={
        <>
          <span role="status" class="sr-only">
            {t("common.loading")}
          </span>
          {props.skeleton}
        </>
      }
    >
      <Match when={props.query.isError}>
        <ErrorState
          title={t("common.errorLoad")}
          description={errorMessage(props.query.error)}
          action={<Button onClick={() => props.query.refetch()}>{t("common.retry")}</Button>}
        />
      </Match>
      <Match when={props.query.data !== undefined}>{props.children(props.query.data as T)}</Match>
    </Switch>
  );
}
