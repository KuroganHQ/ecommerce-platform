import {
  Badge,
  Button,
  Card,
  Checkbox,
  EmptyState,
  linkClass,
  SearchBox,
  SelectField,
  Tabs,
} from "@platform/ui";
import { A, useSearchParams } from "@solidjs/router";
import { createInfiniteQuery } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Match, on, Show, Switch } from "solid-js";
import { BulkDocuments } from "../components/order/BulkDocuments.tsx";
import { customerName } from "../components/order/shared.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { formatDateTime, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { isErased, paymentState, problemState, shippingState } from "../lib/orders.ts";
import { useSearchText } from "../lib/search-text.ts";

const statuses: Schemas["OrderStatus"][] = [
  "pending",
  "confirmed",
  "processing",
  "shipped",
  "delivered",
  "cancelled",
  "returned",
];

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

const views = ["all", "to_ship", "unpaid", "exception"] as const;
type View = (typeof views)[number];

export default function Orders() {
  const [selected, setSelected] = createSignal<Set<string>>(new Set());
  const [status, setStatus] = createSignal<Schemas["OrderStatus"]>();
  // `?customer_id=` from the customers list; anything but a UUID is ignored.
  const [params, setParams] = useSearchParams();
  const customer = () => {
    const id = params.customer_id;
    return typeof id === "string" && UUID.test(id) ? id : undefined;
  };
  const view = (): View => views.find((v) => v !== "all" && params[v] === "true") ?? "all";
  const { q, text, setText } = useSearchText();
  createEffect(on([customer, view], () => setStatus(undefined), { defer: true }));
  const orders = createInfiniteQuery(() => ({
    queryKey: tenantKey("orders", status() ?? "", view(), customer() ?? "", q()),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/orders", {
          params: {
            header: tenantHeader(),
            query: {
              status: status(),
              customer_id: customer(),
              q: q() || undefined,
              ...(view() === "all" ? {} : { [view()]: true }),
              cursor: pageParam,
              limit: 50,
            },
          },
        }),
      ),
    refetchOnMount: "always",
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  }));
  const rows = () => orders.data?.pages.flatMap((page) => page.items) ?? [];
  const total = () => orders.data?.pages[0]?.total;
  const filtered = () => Boolean(q() || status() || customer());
  createEffect(() => {
    tenantKey("orders");
    status();
    view();
    customer();
    q();
    setSelected(new Set<string>());
  });
  const select = (id: string, checked: boolean) =>
    setSelected((current) => {
      const next = new Set(current);
      if (checked) next.add(id);
      else next.delete(id);
      return next;
    });
  const show = (value: string) => {
    const next = views.find((v) => v === value) ?? "all";
    setParams(
      Object.fromEntries(views.map((v) => [v, v === next && v !== "all" ? "true" : undefined])),
    );
  };
  const clear = () => {
    setText("");
    setStatus(undefined);
    setParams({ q: undefined, customer_id: undefined });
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
        <SelectField
          class="w-56"
          hideLabel
          label={t("orders.status")}
          value={status() ?? ""}
          options={[
            { value: "", label: t("orders.allStatuses") },
            ...statuses.map((value) => ({ value, label: t(`orderStatuses.${value}`) })),
          ]}
          onChange={(value) => setStatus(statuses.find((s) => s === value))}
        />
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
                    <p role="status" class="text-sm text-muted-foreground">
                      {plural("orders.count", count())}
                    </p>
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
      <PageHeader title={t("orders.title")} />
      <Show when={customer()}>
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
        items={views.map((value) => ({
          value,
          label: t(`orders.views.${value}`),
          content: list,
        }))}
      />
      <Show keyed when={JSON.stringify(tenantKey("bulk-documents"))}>
        {(_key) => (
          <BulkDocuments
            orders={rows().filter((row) => selected().has(row.id))}
            onClear={() => setSelected(new Set<string>())}
          />
        )}
      </Show>
    </>
  );
}

function Problem(props: { money: Schemas["ExceptionMoney"] }) {
  const state = () => problemState(props.money);
  return (
    <Switch
      fallback={
        <Badge tone="warning" icon="warning">
          {t("orders.toReturn", { amount: props.money.to_return.formatted })}
        </Badge>
      }
    >
      <Match when={state() === "on_its_way"}>
        <Badge tone="info">{t("orders.onItsWay")}</Badge>
      </Match>
      <Match when={state() === "returned"}>
        <Badge>{t("orders.moneyReturned")}</Badge>
      </Match>
    </Switch>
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
                      {(money) => <Problem money={money()} />}
                    </Show>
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
                    <p class="flex flex-wrap gap-1 @2xl:hidden">
                      {paymentBadge()}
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
                  <span class="font-semibold text-heading">{order.total.formatted}</span>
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
