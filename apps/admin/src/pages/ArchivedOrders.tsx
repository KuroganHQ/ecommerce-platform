import { Collapse, EmptyState, type FilterField, linkClass } from "@platform/ui";
import { A } from "@solidjs/router";
import { For, Show } from "solid-js";
import { createFilteredList, FilteredList } from "../components/FilteredList.tsx";
import { amountField, daysField } from "../components/filter-fields.tsx";
import { adminMoney, customerName } from "../components/order/shared.tsx";
import { PageHeader, Th, tableClass, tdClass } from "../components/Page.tsx";
import { formatDateTime, locale, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { useMembership } from "../lib/me.ts";
import { archivedOrderFilter } from "../lib/money-filter.ts";
import { archivedLines, archivedStatus, isErased } from "../lib/orders.ts";

/** Imported historical orders (WP13b, A28): a read-only archive. */
export default function ArchivedOrders() {
  const { can } = useMembership();
  const list = createFilteredList({
    name: "archived-orders",
    read: archivedOrderFilter,
    load: (filter, cursor) =>
      unwrap(
        api.GET("/admin/v1/archived-orders", {
          params: { header: tenantHeader(), query: { ...filter, limit: 50, cursor } },
        }),
      ),
  });
  const { filter, change } = list;
  const fields: readonly FilterField[] = [
    daysField(
      { id: "placed", label: "orders.filter.placed" },
      () => [filter().placed_from, filter().placed_to],
      (placed_from, placed_to) => change({ placed_from, placed_to }),
    ),
    amountField(
      { id: "total", label: "orders.filter.total" },
      () => [filter().currency, filter().total_min, filter().total_max],
      (currency, total_min, total_max) => change({ currency, total_min, total_max }),
    ),
  ];
  return (
    <>
      <PageHeader title={t("data.archive")} description={t("data.archiveHint")} />
      <FilteredList
        list={list}
        search={t("data.archiveSearch")}
        fields={fields}
        total={list.first()?.total}
        count={(n) => plural("orders.count", n)}
        file="archived-orders.csv"
        save={() =>
          api.POST("/admin/v1/archived-orders/export", {
            params: { header: tenantHeader() },
            body: { locale: locale(), filter: filter() },
            parseAs: "blob",
          })
        }
        empty={
          <EmptyState
            icon="archive"
            title={t("data.archiveEmpty")}
            description={t("data.archiveEmptyDesc")}
            action={
              <Show when={can("admin")}>
                <A class={linkClass} href="/data/imports">
                  {t("data.imports")}
                </A>
              </Show>
            }
          />
        }
        noMatch={{ title: t("orders.empty"), description: t("orders.emptyDesc") }}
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
            <For each={list.rows()}>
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
      </FilteredList>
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
