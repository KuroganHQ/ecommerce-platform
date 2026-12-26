import { Card, EmptyState, Tabs } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { createSignal, Show } from "solid-js";
import { WithdrawalList } from "../components/order/WithdrawalList.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { plural, t } from "../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";

const views = ["open", "all"] as const;

export default function Withdrawals() {
  const [view, setView] = createSignal<(typeof views)[number]>("open");
  const query = createQuery(() => ({
    queryKey: tenantKey("withdrawals", view()),
    refetchOnMount: "always",
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/withdrawals", {
          params: { header: tenantHeader(), query: { open: view() === "open" } },
        }),
      ),
  }));
  const list = () => (
    <QueryState query={query}>
      {(data) => (
        <Show
          when={data.items.length}
          fallback={
            <EmptyState
              icon={view() === "open" ? "check-circle" : "retry"}
              title={t(`withdrawals.none.${view()}`)}
              description={t("withdrawals.noneDesc")}
            />
          }
        >
          <Card padding="none">
            <Show when={view() === "open"}>
              <p
                role="status"
                class="border-b border-border bg-subtle px-4 sm:px-5 py-2 text-sm text-muted-foreground"
              >
                {plural("withdrawals.count", data.items.length)}
              </p>
            </Show>
            <WithdrawalList items={data.items} />
          </Card>
        </Show>
      )}
    </QueryState>
  );
  return (
    <>
      <PageHeader title={t("fulfillment.withdrawals")} description={t("withdrawals.desc")} />
      <Tabs
        label={t("orders.views.label")}
        value={view()}
        onChange={(value) => setView(value === "all" ? "all" : "open")}
        items={views.map((value) => ({
          value,
          label: t(`withdrawals.views.${value}`),
          content: list,
        }))}
      />
    </>
  );
}
