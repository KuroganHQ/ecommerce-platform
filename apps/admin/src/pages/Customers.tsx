import { Avatar, EmptyState, type FilterField, linkClass } from "@platform/ui";
import { A } from "@solidjs/router";
import { For, Show } from "solid-js";
import { createFilteredList, FilteredList } from "../components/FilteredList.tsx";
import {
  amountField,
  choiceField,
  daysField,
  languageField,
  numbersField,
} from "../components/filter-fields.tsx";
import { viewMoney } from "../components/order/shared.tsx";
import { PageHeader, Th, tableClass, tdClass } from "../components/Page.tsx";
import { rowTitleClass } from "../components/Row.tsx";
import { formatDate, locale, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { customerFilter } from "../lib/people-filter.ts";

export function Spent(props: { amounts: Schemas["MoneyView"][] }) {
  return (
    <For each={props.amounts} fallback="0">
      {(amount) => <span class="block whitespace-nowrap">{viewMoney(amount)}</span>}
    </For>
  );
}

function useCustomers() {
  const list = createFilteredList({
    name: "customers",
    read: customerFilter,
    load: (filter, cursor) =>
      unwrap(
        api.GET("/admin/v1/customers", {
          params: { header: tenantHeader(), query: { ...filter, limit: 50, cursor } },
        }),
      ),
  });
  const { filter, change } = list;
  const fields: readonly FilterField[] = [
    choiceField(
      { id: "bought", label: "customers.filter.bought" },
      { yes: "customers.filter.boughtYes", no: "customers.filter.boughtNo" },
      () => filter().bought,
      (bought) => change({ bought }),
    ),
    daysField(
      {
        id: "last_order",
        label: "customers.lastOrder",
        hint: "customers.filter.lastOrderHint",
      },
      () => [filter().last_order_from, filter().last_order_to],
      (last_order_from, last_order_to) => change({ last_order_from, last_order_to }),
    ),
    numbersField(
      { id: "orders", label: "customers.filter.ordersCount" },
      () => [filter().orders_min, filter().orders_max],
      (orders_min, orders_max) => change({ orders_min, orders_max }),
    ),
    amountField(
      { id: "spent", label: "customers.spent", hint: "customers.spentHint" },
      () => [filter().currency, filter().spent_min, filter().spent_max],
      (currency, spent_min, spent_max) => change({ currency, spent_min, spent_max }),
    ),
    choiceField(
      { id: "newsletter", label: "customers.newsletter" },
      { yes: "customers.filter.newsletterYes", no: "customers.filter.newsletterNo" },
      () => filter().newsletter,
      (newsletter) => change({ newsletter }),
    ),
    daysField(
      { id: "signed_up", label: "customers.filter.signedUp" },
      () => [filter().signed_up_from, filter().signed_up_to],
      (signed_up_from, signed_up_to) => change({ signed_up_from, signed_up_to }),
    ),
    languageField(
      () => filter().locale,
      (locale) => change({ locale }),
    ),
  ];
  return { list, fields };
}

export default function Customers() {
  const { list, fields } = useCustomers();
  const wide = "hidden @2xl:table-cell";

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
      <FilteredList
        list={list}
        search={t("customers.search")}
        fields={fields}
        total={list.first()?.total}
        count={(n) => plural("customers.count", n)}
        file="customers.csv"
        save={() =>
          api.POST("/admin/v1/customers/export", {
            params: { header: tenantHeader() },
            body: { locale: locale(), filter: list.filter() },
            parseAs: "blob",
          })
        }
        empty={
          <EmptyState
            icon="user"
            title={t("customers.none")}
            description={t("customers.noneDesc")}
            action={
              <A class={linkClass} href="/orders">
                {t("customers.allOrders")}
              </A>
            }
          />
        }
        noMatch={{
          title: t("customers.noMatch"),
          description: t("customers.noMatchFilters"),
        }}
      >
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
            <For each={list.rows()}>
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
                      {c.orders > 0 ? plural("orders.count", c.orders) : t("customers.noOrder")}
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
      </FilteredList>
    </>
  );
}
