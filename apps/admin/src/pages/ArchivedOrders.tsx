import { Button, Card, Collapse, EmptyState, linkClass, SearchBox } from "@platform/ui";
import { A } from "@solidjs/router";
import { createInfiniteQuery } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { adminMoney, customerName } from "../components/order/shared.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { formatDateTime, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { archivedLines, archivedStatus, isErased } from "../lib/orders.ts";

/** Imported historical orders (WP13b, A28): a read-only archive. */
export default function ArchivedOrders() {
  const [q, setQ] = createSignal("");
  const { can } = useMembership();
  const list = createInfiniteQuery(() => ({
    queryKey: tenantKey("archived-orders", q().trim()),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/archived-orders", {
          params: {
            header: tenantHeader(),
            query: { q: q().trim() || undefined, limit: 50, cursor: pageParam },
          },
        }),
      ),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  }));
  const rows = () => list.data?.pages.flatMap((p) => p.items) ?? [];
  return (
    <>
      <PageHeader title={t("data.archive")} description={t("data.archiveHint")} />
      <div class="mb-4 flex flex-wrap items-center gap-2">
        <SearchBox
          class="min-w-60 max-w-md flex-1"
          label={t("data.archiveSearch")}
          placeholder={t("data.archiveSearch")}
          clearLabel={t("common.clearSearch")}
          value={q()}
          onChange={setQ}
        />
      </div>
      <QueryState query={list}>
        {() => (
          <Show
            when={rows().length}
            fallback={
              <EmptyState
                icon={q().trim() ? "search" : "archive"}
                title={q().trim() ? t("orders.empty") : t("data.archiveEmpty")}
                description={q().trim() ? undefined : t("data.archiveEmptyDesc")}
                action={
                  <Show when={!q().trim() && can("admin")}>
                    <A class={linkClass} href="/data/imports">
                      {t("data.imports")}
                    </A>
                  </Show>
                }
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
                    {t("data.more")}
                  </Button>
                ) : undefined
              }
            >
              <table class={tableClass} aria-label={t("data.archive")}>
                <thead>
                  <tr>
                    <Th>{t("orders.order")}</Th>
                    <Th class="hidden @2xl:table-cell">{t("data.customer")}</Th>
                    <Th class="hidden @2xl:table-cell">{t("orders.status")}</Th>
                    <Th class="text-right">{t("data.total")}</Th>
                  </tr>
                </thead>
                <tbody>
                  <For each={rows()}>
                    {(o) => (
                      <tr>
                        <td class={`${tdClass} align-top`}>
                          <span class="wrap-anywhere font-semibold text-heading">{o.number}</span>
                          <p class="figures text-xs text-muted-foreground">
                            {formatDateTime(o.placed_at)}
                          </p>
                          <div class="@2xl:hidden">
                            <Customer order={o} />
                            <Show when={o.status_label}>
                              <Status label={o.status_label} />
                            </Show>
                          </div>
                          <Goods order={o} />
                        </td>
                        <td class={`${tdClass} hidden align-top @2xl:table-cell`}>
                          <Customer order={o} />
                        </td>
                        <td class={`${tdClass} hidden align-top @2xl:table-cell`}>
                          <Status label={o.status_label} />
                        </td>
                        <td
                          class={`${tdClass} figures whitespace-nowrap text-right align-top font-semibold text-heading`}
                        >
                          {adminMoney(o.total_minor, o.currency)}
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

function Status(props: { label: string | null | undefined }) {
  const said = () => {
    const known = props.label ? archivedStatus(props.label) : undefined;
    return known && t(known);
  };
  return (
    <>
      <p class="wrap-anywhere">{said() ?? props.label ?? "—"}</p>
      <Show when={said() && said() !== props.label?.trim()}>
        <p class="wrap-anywhere text-xs text-muted-foreground">
          {t("data.oldStatus")}: {props.label}
        </p>
      </Show>
    </>
  );
}

function Customer(props: { order: Schemas["ArchivedOrder"] }) {
  return (
    <>
      <p class="wrap-anywhere">{customerName(props.order.name, props.order.email)}</p>
      <Show when={props.order.name && !isErased(props.order.email)}>
        <p class="wrap-anywhere text-xs text-muted-foreground">{props.order.email}</p>
      </Show>
    </>
  );
}

function Goods(props: { order: Schemas["ArchivedOrder"] }) {
  const lines = () => archivedLines(props.order.lines);
  return (
    <Show
      when={lines().length}
      fallback={<p class="text-xs text-muted-foreground">{t("data.noItems")}</p>}
    >
      <Collapse
        summary={t("data.showItems", {
          count: lines().reduce((sum, line) => sum + line.quantity, 0),
        })}
      >
        <ul class="pb-1">
          <For each={lines()}>
            {(line) => (
              <li class="wrap-anywhere">
                <span class="figures">{line.quantity} ×</span> {line.name}
              </li>
            )}
          </For>
        </ul>
      </Collapse>
    </Show>
  );
}
