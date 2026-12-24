import { Button, Card, ErrorState, Icon, linkClass, Skeleton } from "@platform/ui";
import { A, Navigate, useSearchParams } from "@solidjs/router";
import { createQuery } from "@tanstack/solid-query";
import { For, type JSX, Match, Show, Switch } from "solid-js";
import { NextSteps } from "../components/NextSteps.tsx";
import { lateText } from "../components/order/shared.tsx";
import { PageHeader } from "../components/Page.tsx";
import { errorMessage, formatDay, locale, plural, t } from "../i18n/index.ts";
import { formatNumber, presetRange } from "../lib/analytics.ts";
import { api, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { formatMoney } from "../lib/money.ts";
import { type TodoRow, todoRows } from "../lib/todo.ts";

const num = (n: number) => formatNumber(n, locale());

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
  const todo = createQuery(() => ({
    queryKey: tenantKey("todo"),
    queryFn: () => unwrap(api.GET("/admin/v1/todo", { params: { header: tenantHeader() } })),
    refetchOnMount: "always",
  }));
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

  return (
    <>
      <PageHeader title={t("nav.home")} description={t("home.lead")} />
      <div class="flex flex-col gap-4">
        <Show when={!newShop() || rows().length > 0}>
          <Card labelledBy="todo" title={t("home.todo")} padding="none">
            <Loaded query={todo} skeleton={<TodoSkeleton />}>
              {() => (
                <Show when={rows().length > 0} fallback={<Nothing />}>
                  <ul class="divide-y divide-border">
                    <For each={rows()}>
                      {(row) => (
                        <li>
                          <TodoLink row={row} />
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
              )}
            </Loaded>
          </Card>
        </Show>
        <Show when={newShop()}>
          <NextSteps />
        </Show>
        <Card
          labelledBy="last-30-days"
          title={t("dashboard.last30")}
          actions={
            <A href="/analytics" class={`text-sm ${linkClass}`}>
              {t("home.fullReport")}
            </A>
          }
          padding="none"
        >
          <Loaded query={report} skeleton={<StatsSkeleton />}>
            {(data) => (
              <dl class={statGrid}>
                <For each={data.sales} fallback={<Stat label={t("dashboard.revenue")} value="—" />}>
                  {(s) => (
                    <Stat
                      label={t("home.revenueIn", { currency: s.currency })}
                      value={formatMoney(s.revenue_minor, s.currency, locale())}
                    />
                  )}
                </For>
                <Stat
                  label={t("dashboard.orders")}
                  value={num(data.sales.reduce((sum, s) => sum + s.orders, 0))}
                />
              </dl>
            )}
          </Loaded>
        </Card>
      </div>
    </>
  );
}

const rowClass = "flex min-h-16 items-center gap-3 px-4 py-2.5";

const said = (detail: NonNullable<TodoRow["detail"]>) =>
  detail.late === undefined
    ? t(detail.text, { date: formatDay(detail.date) })
    : lateText(detail.late);

function TodoLink(props: { row: TodoRow }) {
  return (
    <A href={props.row.href} class={`${rowClass} hover:bg-muted`}>
      <span class="flex min-w-0 flex-1 flex-col text-sm">
        <span class="figures font-semibold text-heading">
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
      <Icon name="chevron-right" class="shrink-0 text-muted-foreground" />
    </A>
  );
}

function Nothing() {
  return (
    <p class={`${rowClass} text-sm`}>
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

const statGrid = "flex flex-wrap gap-x-8 gap-y-4 p-4 sm:grid sm:grid-cols-3";

function Stat(props: { label: string; value: string }) {
  return (
    <div class="flex min-h-13 flex-col gap-1">
      <dt class="text-sm text-muted-foreground">{props.label}</dt>
      <dd class="figures text-xl font-semibold tracking-tight whitespace-nowrap text-heading">
        {props.value}
      </dd>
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
        <div class="p-4">
          <ErrorState
            title={t("common.errorLoad")}
            description={errorMessage(props.query.error)}
            action={<Button onClick={() => props.query.refetch()}>{t("common.retry")}</Button>}
          />
        </div>
      </Match>
      <Match when={props.query.data !== undefined}>{props.children(props.query.data as T)}</Match>
    </Switch>
  );
}
