import {
  Button,
  buttonClass,
  Card,
  Checkbox,
  EmptyState,
  Icon,
  linkClass,
  listTableClass,
  SearchBox,
  Tabs,
} from "@platform/ui";
import { A, useNavigate, useSearchParams } from "@solidjs/router";
import { createInfiniteQuery } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, mapArray, Show } from "solid-js";
import { BulkDocuments } from "../components/order/BulkDocuments.tsx";
import { Journey } from "../components/order/Journey.tsx";
import { OrderExport } from "../components/order/OrderExport.tsx";
import { OrderFilters } from "../components/order/OrderFilters.tsx";
import { PohodaExport } from "../components/order/PohodaExport.tsx";
import { customerName, Picture, viewMoney } from "../components/order/shared.tsx";
import { PageHeader, QueryState, Th, tdClass } from "../components/Page.tsx";
import { SelectAll } from "../components/Row.tsx";
import {
  useSavedViews,
  ViewButton,
  ViewDialogs,
  type ViewTask,
} from "../components/SavedViews.tsx";
import { formatDateTime, formatRecent, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { keepRowsOfSameShop, tenantKey, useMembership } from "../lib/me.ts";
import { orderFilter, VIEWS } from "../lib/order-filter.ts";
import { isErased } from "../lib/orders.ts";
import { viewParams, viewQuery } from "../lib/saved-views.ts";
import { useSearchText } from "../lib/search-text.ts";

export default function Orders() {
  const [selected, setSelected] = createSignal<Set<string>>(new Set());
  const { can } = useMembership();
  const [params, setParams] = useSearchParams();
  const filter = createMemo(() => orderFilter(params));
  const view = () => VIEWS.find((v) => v !== "all" && filter()[v]) ?? "all";
  const { text, setText } = useSearchText();
  const navigate = useNavigate();
  const views = useSavedViews("orders");
  const [task, setTask] = createSignal<ViewTask>();
  const query = createMemo(() => viewQuery(filter()));
  const saved = createMemo(() =>
    views().find(
      (v) => v.id === params.view && viewQuery(orderFilter(viewParams(v.query))) === query(),
    ),
  );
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
    placeholderData: keepRowsOfSameShop,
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
    const chosen = views().find((v) => v.id === value);
    if (chosen) return navigate(`/orders?view=${chosen.id}&${chosen.query}`);
    if (saved()) return navigate(next === "all" ? "/orders" : `/orders?${next}=true`);
    setParams({
      view: undefined,
      ...Object.fromEntries(VIEWS.map((v) => [v, v === next && v !== "all" ? "true" : undefined])),
    });
  };
  const clear = () => {
    setText("");
    const others = Object.keys(filter()).filter((key) => key !== view());
    setParams(Object.fromEntries(["view", ...others].map((key) => [key, undefined])));
  };
  const list = () => (
    <>
      <OrderFilters
        filter={filter()}
        onChange={setParams}
        busy={orders.isPlaceholderData && t("common.loading")}
        search={
          <SearchBox
            label={t("orders.search")}
            placeholder={t("orders.search")}
            clearLabel={t("common.clearSearch")}
            value={text()}
            onChange={setText}
          />
        }
        actions={
          <Show when={can("admin")}>
            <OrderExport
              filter={filter()}
              total={total() ?? 0}
              selected={picked().map((row) => row.id)}
            />
          </Show>
        }
        summary={
          <Show when={total() !== undefined}>
            <p role="status">{plural("orders.count", total() ?? 0)}</p>
          </Show>
        }
        aside={
          <ViewButton
            open={saved()}
            query={query() === `${view()}=true` ? "" : query()}
            onAsk={setTask}
          />
        }
      />
      <div inert={orders.isPlaceholderData}>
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
                <OrderTable
                  rows={rows()}
                  selected={selected()}
                  onSelect={select}
                  onSelectAll={(all) =>
                    setSelected(new Set(all ? rows().map((row) => row.id) : []))
                  }
                />
              </Card>
            </Show>
          )}
        </QueryState>
      </div>
    </>
  );
  const fixedTabs = VIEWS.map((value) => ({
    value,
    get label() {
      return t(`orders.views.${value}`);
    },
  }));
  const savedTabs = mapArray(
    () => views().map((v) => v.id),
    (value) => ({
      value,
      get label() {
        return <span class="max-w-60 truncate">{views().find((v) => v.id === value)?.name}</span>;
      },
    }),
  );
  return (
    <>
      <PageHeader
        title={t("orders.title")}
        actions={
          <>
            <Show when={can("admin")}>
              <PohodaExport />
            </Show>
            <A href="/orders/new" rel="external" class={buttonClass({ variant: "confirm" })}>
              <Icon name="plus" />
              {t("newOrder.title")}
            </A>
          </>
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
        value={saved()?.id ?? view()}
        onChange={show}
        items={[...fixedTabs, ...savedTabs()]}
        panel={list}
      />
      <ViewDialogs
        list="orders"
        task={task()}
        onSaved={(id) => setParams({ view: id }, { replace: true })}
        onClose={() => setTask(undefined)}
      />
      <Show keyed when={JSON.stringify(tenantKey("bulk-documents"))}>
        {(_key) => (
          <BulkDocuments orders={picked()} onClear={() => setSelected(new Set<string>())} />
        )}
      </Show>
    </>
  );
}

const MAX_PICTURES = 3;

function Goods(props: { order: Schemas["AdminOrderSummary"] }) {
  const rest = () => props.order.line_count - MAX_PICTURES;
  return (
    <div class="flex w-max shrink-0 items-center gap-1.5">
      <div class="flex">
        <For each={props.order.pictures}>
          {(image, i) => (
            <span class={`shrink-0 rounded-md ring-2 ring-background ${i() ? "-ml-3" : ""}`}>
              <Picture image={image} />
            </span>
          )}
        </For>
      </div>
      <Show when={rest() > 0}>
        <span aria-hidden="true" class="figures text-xs font-semibold text-foreground">
          +{rest()}
        </span>
      </Show>
    </div>
  );
}

function OrderTable(props: {
  rows: Schemas["AdminOrderSummary"][];
  selected: Set<string>;
  onSelect: (id: string, checked: boolean) => void;
  onSelectAll: (all: boolean) => void;
}) {
  const wide = "hidden @3xl:table-cell";
  const widest = "hidden @5xl:table-cell";
  return (
    <table class={listTableClass}>
      <thead>
        <tr>
          <Th class="w-10 @max-3xl:pr-0">
            <SelectAll
              label={plural("orders.selectShown", props.rows.length)}
              rows={props.rows.length}
              chosen={props.rows.filter((row) => props.selected.has(row.id)).length}
              onChange={props.onSelectAll}
            />
          </Th>
          <Th>{t("orders.order")}</Th>
          <Th class={wide}>{t("orders.customer")}</Th>
          <Th class={wide}>{t("orders.goods")}</Th>
          <Th class={wide}>{t("journey.column")}</Th>
          <Th class={widest}>{t("orders.payAndShip")}</Th>
          <Th class="text-right @max-3xl:pl-1">{t("orders.total")}</Th>
        </tr>
      </thead>
      <tbody>
        <For each={props.rows}>
          {(order) => {
            const name = () => (
              <>
                <p class="wrap-anywhere @3xl:max-w-64 @3xl:truncate" title={order.email}>
                  {customerName(order.customer_name, order.email)}
                </p>
                <Show when={order.customer_name && !isErased(order.email)}>
                  <p class="wrap-anywhere text-xs text-muted-foreground @3xl:max-w-64 @3xl:truncate">
                    {order.email}
                  </p>
                </Show>
              </>
            );
            const method = () => t(`paymentKinds.${order.payment_method}`);
            const carrier = () => t(`carriers.${order.carrier}`);
            const pieces = () => plural("orders.pieces", order.item_count);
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
                  <A
                    class="font-semibold text-heading after:absolute after:inset-0 hover:text-accent-700 hover:underline"
                    href={`/orders/${order.id}`}
                  >
                    {order.number}
                  </A>
                  <p
                    class="whitespace-nowrap text-xs text-muted-foreground"
                    title={formatDateTime(order.placed_at)}
                  >
                    {formatRecent(order.placed_at)}
                  </p>
                  <div class="mt-1 grid grid-cols-1 gap-2 @3xl:hidden">
                    <div>{name()}</div>
                    <Journey order={order} />
                    <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
                      <Goods order={order} />
                      <p class="min-w-28 flex-1 text-xs text-muted-foreground">
                        {method()}, {carrier()}
                      </p>
                    </div>
                  </div>
                </td>
                <td class={`${tdClass} ${wide} @min-[66rem]:min-w-48`}>{name()}</td>
                <td class={`${tdClass} ${wide}`}>
                  <Goods order={order} />
                </td>
                <td class={`${tdClass} ${wide} min-w-48`}>
                  <Journey order={order} />
                  <p class="mt-1 text-xs text-muted-foreground @5xl:hidden">
                    {method()}, {carrier()}
                  </p>
                </td>
                <td class={`${tdClass} ${widest} min-w-44 max-w-52`}>
                  <p>{method()}</p>
                  <p class="text-xs text-muted-foreground">{carrier()}</p>
                </td>
                <td
                  class={`${tdClass} figures whitespace-nowrap text-right align-top @max-3xl:pl-1 @3xl:align-middle`}
                >
                  <span class="font-semibold text-heading">{viewMoney(order.total)}</span>
                  <p class="text-xs text-muted-foreground">{pieces()}</p>
                </td>
              </tr>
            );
          }}
        </For>
      </tbody>
    </table>
  );
}
