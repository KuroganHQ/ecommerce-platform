import {
  Badge,
  Button,
  buttonClass,
  Card,
  Checkbox,
  EmptyState,
  linkClass,
  SearchBox,
  Tabs,
} from "@platform/ui";
import { A, useSearchParams } from "@solidjs/router";
import { createInfiniteQuery } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { BulkDocuments } from "../components/order/BulkDocuments.tsx";
import { OrderExport } from "../components/order/OrderExport.tsx";
import { OrderFilters } from "../components/order/OrderFilters.tsx";
import { customerName, ProblemBadge, ReturnBadge, viewMoney } from "../components/order/shared.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { formatDateTime, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { orderFilter, VIEWS } from "../lib/order-filter.ts";
import { isErased, paymentState, shippingState } from "../lib/orders.ts";
import { useSearchText } from "../lib/search-text.ts";

export default function Orders() {
  const [selected, setSelected] = createSignal<Set<string>>(new Set());
  const { can } = useMembership();
  const [params, setParams] = useSearchParams();
  const filter = createMemo(() => orderFilter(params));
  const view = () => VIEWS.find((v) => v !== "all" && filter()[v]) ?? "all";
  const { text, setText } = useSearchText();
  const orders = createInfiniteQuery(() => ({
    queryKey: tenantKey("orders", filter()),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/orders", {
          params: {
            header: tenantHeader(),
            query: { ...filter(), cursor: pageParam, limit: 50 },
          },
        }),
      ),
    refetchOnMount: "always",
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  }));
  const rows = () => orders.data?.pages.flatMap((page) => page.items) ?? [];
  const total = () => orders.data?.pages[0]?.total;
  const filtered = () => Object.keys(filter()).some((key) => key !== view());
  createEffect(() => {
    tenantKey("orders");
    filter();
    setSelected(new Set<string>());
  });
  const select = (id: string, checked: boolean) =>
    setSelected((current) => {
      const next = new Set(current);
      if (checked) next.add(id);
      else next.delete(id);
      return next;
    });
  const picked = () => rows().filter((row) => selected().has(row.id));
  const show = (value: string) => {
    const next = VIEWS.find((v) => v === value) ?? "all";
    setParams(
      Object.fromEntries(VIEWS.map((v) => [v, v === next && v !== "all" ? "true" : undefined])),
    );
  };
  const clear = () => {
    setText("");
    const others = Object.keys(filter()).filter((key) => key !== view());
    setParams(Object.fromEntries(others.map((key) => [key, undefined])));
  };
  const list = () => (
    <>
      <div class="mb-4 flex flex-wrap items-center gap-2">
        <SearchBox
          class="min-w-60 flex-1"
          label={t("orders.search")}
          placeholder={t("orders.search")}
          clearLabel={t("common.clearSearch")}
          value={text()}
          onChange={setText}
        />
        <OrderFilters filter={filter()} onChange={setParams} />
      </div>
      <QueryState query={orders}>
        {() => (
          <Show
            when={rows().length}
            fallback={
              <Show
                when={filtered()}
                fallback={
                  <EmptyState
                    icon={view() === "all" ? "list-task" : "check-circle"}
                    title={t(`orders.none.${view()}`)}
                    description={t(`orders.noneDesc.${view()}`)}
                    action={
                      <Show when={view() === "all"}>
                        <A class={linkClass} href="/products">
                          {t("orders.toProducts")}
                        </A>
                      </Show>
                    }
                  />
                }
              >
                <EmptyState
                  icon="search"
                  title={t("orders.empty")}
                  description={t("orders.emptyDesc")}
                  action={<Button onClick={clear}>{t("orders.clearFilters")}</Button>}
                />
              </Show>
            }
          >
            <Card
              padding="none"
              footer={
                orders.hasNextPage ? (
                  <Button
                    loading={orders.isFetchingNextPage}
                    onClick={() => void orders.fetchNextPage()}
                  >
                    {t("common.loadMore")}
                  </Button>
                ) : undefined
              }
            >
              <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 border-b border-border bg-subtle px-3 py-2">
                <Checkbox
                  label={plural("orders.selectShown", rows().length)}
                  checked={rows().every((row) => selected().has(row.id))}
                  onChange={(checked) =>
                    setSelected(new Set(checked ? rows().map((row) => row.id) : []))
                  }
                />
                <Show when={total()}>
                  {(count) => (
                    <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
                      <p role="status" class="text-sm text-muted-foreground">
                        {plural("orders.count", count())}
                      </p>
                      <Show when={can("admin")}>
                        <OrderExport
                          filter={filter()}
                          total={count()}
                          selected={picked().map((row) => row.id)}
                        />
                      </Show>
                    </div>
                  )}
                </Show>
              </div>
              <OrderTable rows={rows()} selected={selected()} onSelect={select} />
            </Card>
          </Show>
        )}
      </QueryState>
    </>
  );
  return (
    <>
      <PageHeader
        title={t("orders.title")}
        actions={
          <A href="/orders/new" rel="external" class={buttonClass({ variant: "confirm" })}>
            {t("newOrder.title")}
          </A>
        }
      />
      <Show when={filter().customer_id}>
        {(id) => (
          <p class="mb-4 flex flex-wrap items-center gap-x-3 gap-y-1 text-sm">
            <span>{t("customers.filtered")}</span>
            <A class={linkClass} href={`/customers/${id()}`}>
              {t("customers.open")}
            </A>
            <A class={linkClass} href="/orders">
              {t("customers.allOrders")}
            </A>
          </p>
        )}
      </Show>
      <Tabs
        label={t("orders.views.label")}
        value={view()}
        onChange={show}
        items={VIEWS.map((value) => ({
          value,
          label: t(`orders.views.${value}`),
          content: list,
        }))}
      />
      <Show keyed when={JSON.stringify(tenantKey("bulk-documents"))}>
        {(_key) => (
          <BulkDocuments
            orders={picked()}
            onClear={() => setSelected(new Set<string>())}
          />
        )}
      </Show>
    </>
  );
}

function OrderTable(props: {
  rows: Schemas["AdminOrderSummary"][];
  selected: Set<string>;
  onSelect: (id: string, checked: boolean) => void;
}) {
  const wide = "hidden @3xl:table-cell";
  const state = "hidden @2xl:table-cell";
  return (
    <table class={tableClass}>
      <thead>
        <tr>
          <Th srOnly class="w-10 @max-3xl:pr-0">
            {t("orders.selected")}
          </Th>
          <Th>{t("orders.order")}</Th>
          <Th class={wide}>{t("orders.customer")}</Th>
          <Th class="hidden text-right @4xl:table-cell">{t("orders.items")}</Th>
          <Th class={state}>{t("orders.payment")}</Th>
          <Th class={state}>{t("orders.shipping")}</Th>
          <Th class="text-right @max-3xl:pl-1">{t("orders.total")}</Th>
        </tr>
      </thead>
      <tbody>
        <For each={props.rows}>
          {(order) => {
            const payment = paymentState(order);
            const shipping = shippingState(order);
            const paymentBadge = () => (
              <Badge tone={payment.tone}>{t(`paymentStatuses.${payment.key}`)}</Badge>
            );
            const shippingBadge = () => (
              <Badge tone={shipping.tone}>{t(`shippingStates.${shipping.key}`)}</Badge>
            );
            return (
              <tr class="relative hover:bg-subtle">
                <td class={`${tdClass} relative z-10 align-top @max-3xl:pr-0 @3xl:align-middle`}>
                  <Checkbox
                    label={
                      <span class="sr-only">
                        {t("fulfillment.selectOrder", { number: order.number })}
                      </span>
                    }
                    checked={props.selected.has(order.id)}
                    onChange={(checked) => props.onSelect(order.id, checked)}
                  />
                </td>
                <td class={`${tdClass} @max-3xl:w-full @max-3xl:max-w-0 @max-3xl:pr-0`}>
                  <div class="flex flex-wrap items-center gap-x-2 gap-y-1">
                    <A
                      class="font-semibold text-heading after:absolute after:inset-0 hover:text-accent-700 hover:underline"
                      href={`/orders/${order.id}`}
                    >
                      {order.number}
                    </A>
                    <Show when={order.exception_money}>
                      {(money) => <ProblemBadge money={money()} />}
                    </Show>
                    <ReturnBadge order={order} />
                  </div>
                  <p class="figures text-xs text-muted-foreground">
                    {formatDateTime(order.placed_at)}
                  </p>
                  <div class="mt-1 grid grid-cols-1 gap-1.5 @3xl:hidden">
                    <div>
                      <p class="wrap-anywhere">{customerName(order.customer_name, order.email)}</p>
                      <Show when={order.customer_name && !isErased(order.email)}>
                        <p class="wrap-anywhere text-xs text-muted-foreground">{order.email}</p>
                      </Show>
                    </div>
                    <p class="flex flex-wrap items-center gap-x-1.5 gap-y-1 @2xl:hidden">
                      {paymentBadge()}
                      <Show when={payment.key !== "on_delivery"}>
                        <span class="text-xs text-muted-foreground">
                          {t(`paymentKinds.${order.payment_method}`)}
                        </span>
                      </Show>
                      {shippingBadge()}
                    </p>
                  </div>
                </td>
                <td class={`${tdClass} ${wide}`}>
                  <p class="wrap-anywhere">{customerName(order.customer_name, order.email)}</p>
                  <Show when={order.customer_name && !isErased(order.email)}>
                    <p class="wrap-anywhere text-xs text-muted-foreground">{order.email}</p>
                  </Show>
                </td>
                <td class={`${tdClass} figures hidden text-right @4xl:table-cell`}>
                  {order.item_count}
                </td>
                <td class={`${tdClass} ${state}`}>
                  {paymentBadge()}
                  <p class="mt-0.5 whitespace-nowrap text-xs text-muted-foreground">
                    {t(`paymentKinds.${order.payment_method}`)}
                  </p>
                </td>
                <td class={`${tdClass} ${state}`}>{shippingBadge()}</td>
                <td
                  class={`${tdClass} figures whitespace-nowrap text-right align-top @max-3xl:pl-1 @3xl:align-middle`}
                >
                  <span class="font-semibold text-heading">{viewMoney(order.total)}</span>
                  <p class="text-xs text-muted-foreground @4xl:hidden">
                    {plural("orders.pieces", order.item_count)}
                  </p>
                </td>
              </tr>
            );
          }}
        </For>
      </tbody>
    </table>
  );
}
