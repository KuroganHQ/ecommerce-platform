import { Avatar, Button, Card, EmptyState, linkClass, SearchBox } from "@platform/ui";
import { A } from "@solidjs/router";
import { createInfiniteQuery } from "@tanstack/solid-query";
import { For, Show } from "solid-js";
import { viewMoney } from "../components/order/shared.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { rowTitleClass } from "../components/Row.tsx";
import { formatDate, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { useSearchText } from "../lib/search-text.ts";

export function Spent(props: { amounts: Schemas["MoneyView"][] }) {
  return (
    <For each={props.amounts} fallback="0">
      {(amount) => <span class="block whitespace-nowrap">{viewMoney(amount)}</span>}
    </For>
  );
}

export default function Customers() {
  const { q, text, setText } = useSearchText();
  const list = createInfiniteQuery(() => ({
    queryKey: tenantKey("customers", q()),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/customers", {
          params: {
            header: tenantHeader(),
            query: { q: q() || undefined, limit: 50, cursor: pageParam },
          },
        }),
      ),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  }));
  const rows = () => list.data?.pages.flatMap((p) => p.items) ?? [];
  const wide = "hidden @2xl:table-cell";
  const toOrders = () => (
    <A class={linkClass} href="/orders">
      {t("customers.allOrders")}
    </A>
  );

  return (
    <>
      <PageHeader
        title={t("customers.title")}
        description={
          <>
            {t("customers.desc")}{" "}
            <A class={linkClass} href="/orders">
              {t("orders.title")}
            </A>
            .
          </>
        }
      />
      <div class="mb-4 flex flex-wrap items-center gap-2">
        <SearchBox
          class="min-w-60 flex-1"
          label={t("customers.search")}
          placeholder={t("customers.search")}
          clearLabel={t("common.clearSearch")}
          value={text()}
          onChange={setText}
        />
      </div>
      <QueryState query={list}>
        {(data) => (
          <Show
            when={rows().length > 0}
            fallback={
              <EmptyState
                icon={q() ? "search" : "user"}
                title={q() ? t("customers.noMatch") : t("customers.none")}
                description={q() ? t("customers.noMatchDesc") : t("customers.noneDesc")}
                action={toOrders()}
              />
            }
          >
            <Card
              padding="none"
              footer={
                list.hasNextPage ? (
                  <Button
                    loading={list.isFetchingNextPage}
                    onClick={() => void list.fetchNextPage()}
                  >
                    {t("common.loadMore")}
                  </Button>
                ) : undefined
              }
            >
              <p
                role="status"
                class="border-b border-border bg-subtle px-4 sm:px-5 py-2 text-sm text-muted-foreground"
              >
                {plural("customers.count", data.pages[0]?.total ?? 0)}
              </p>
              <table class={tableClass}>
                <thead>
                  <tr>
                    <Th>{t("customers.customer")}</Th>
                    <Th class={`text-right ${wide}`}>{t("customers.orders")}</Th>
                    <Th class="text-right">{t("customers.spent")}</Th>
                    <Th class={`text-right ${wide}`}>{t("customers.lastOrder")}</Th>
                  </tr>
                </thead>
                <tbody>
                  <For each={rows()}>
                    {(c) => (
                      <tr class="relative hover:bg-subtle">
                        <td class={tdClass}>
                          <div class="flex items-center gap-3">
                            <span class="@max-2xl:hidden">
                              <Avatar name={c.name ?? c.email} size={32} />
                            </span>
                            <div class="min-w-0">
                              <A class={rowTitleClass} href={`/customers/${c.id}`}>
                                {c.name ?? c.email}
                              </A>
                              <Show when={c.name}>
                                <p class="wrap-anywhere text-xs text-muted-foreground">{c.email}</p>
                              </Show>
                            </div>
                          </div>
                        </td>
                        <td class={`${tdClass} figures text-right ${wide}`}>{c.orders}</td>
                        <td class={`${tdClass} figures text-right font-semibold text-heading`}>
                          <Show when={c.orders > 0} fallback={<span class={wide}>0</span>}>
                            <Spent amounts={c.spent} />
                          </Show>
                          <p class="text-xs font-normal text-muted-foreground @2xl:hidden">
                            {c.orders > 0
                              ? plural("orders.count", c.orders)
                              : t("customers.noOrder")}
                          </p>
                          <Show when={c.last_order_at}>
                            {(at) => (
                              <p class="whitespace-nowrap text-xs font-normal text-muted-foreground @2xl:hidden">
                                {t("customers.lastOn", { date: formatDate(at()) })}
                              </p>
                            )}
                          </Show>
                        </td>
                        <td
                          class={`${tdClass} figures whitespace-nowrap text-right text-muted-foreground ${wide}`}
                        >
                          {c.last_order_at ? formatDate(c.last_order_at) : t("customers.noOrder")}
                        </td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </Card>
          </Show>
        )}
      </QueryState>
    </>
  );
}
