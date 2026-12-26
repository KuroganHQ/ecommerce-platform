import { EmptyState, type FilterField } from "@platform/ui";
import { createFilteredList, FilteredList } from "../components/FilteredList.tsx";
import { daysField, flagField, optionsField } from "../components/filter-fields.tsx";
import { WithdrawalList } from "../components/order/WithdrawalList.tsx";
import { PageHeader } from "../components/Page.tsx";
import { locale, plural, t } from "../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../lib/api.ts";
import { RETURN_STATES, withdrawalFilter } from "../lib/money-filter.ts";

const VIEWS = [
  { value: "open", label: "withdrawals.views.open", query: "" },
  { value: "all", label: "withdrawals.views.all", query: "open=false" },
] as const;

export default function Withdrawals() {
  const list = createFilteredList({
    name: "withdrawals",
    read: withdrawalFilter,
    load: (filter, cursor) =>
      unwrap(
        api.GET("/admin/v1/withdrawals", {
          params: { header: tenantHeader(), query: { ...filter, cursor, limit: 50 } },
        }),
      ),
    refetchOnMount: "always",
  });
  const { filter, change } = list;
  const view = () => (filter().open === false ? "all" : "open");
  const fields: readonly FilterField[] = [
    optionsField(
      { id: "state", label: "pay.status" },
      () => RETURN_STATES.map((value) => ({ value, label: t(`returnStates.${value}`) })),
      () => filter().state,
      (state) => change({ state, open: state?.includes("refunded") ? false : filter().open }),
    ),
    daysField(
      { id: "due", label: "withdrawals.due" },
      () => [filter().due_from, filter().due_to],
      (due_from, due_to) => change({ due_from, due_to }),
    ),
    flagField(
      { id: "overdue", label: "withdrawals.overdue", option: "withdrawals.overdueOnly" },
      () => filter().overdue,
      (overdue) => change({ overdue }),
    ),
  ];
  return (
    <>
      <PageHeader title={t("fulfillment.withdrawals")} description={t("withdrawals.desc")} />
      <FilteredList
        list={list}
        views={VIEWS}
        fields={fields}
        total={list.first()?.total}
        count={(n) => plural(view() === "open" ? "withdrawals.count" : "withdrawals.countAll", n)}
        file="withdrawals.csv"
        save={() =>
          api.POST("/admin/v1/withdrawals/export", {
            params: { header: tenantHeader() },
            body: { locale: locale(), filter: filter() },
            parseAs: "blob",
          })
        }
        empty={
          <EmptyState
            icon={view() === "open" ? "check-circle" : "retry"}
            title={t(`withdrawals.none.${view()}`)}
            description={t("withdrawals.noneDesc")}
          />
        }
        noMatch={{ title: t("withdrawals.noMatches") }}
      >
        <WithdrawalList items={list.rows()} />
      </FilteredList>
    </>
  );
}
