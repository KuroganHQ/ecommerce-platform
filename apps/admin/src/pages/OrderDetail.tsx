import { Alert, Card, type Tone } from "@platform/ui";
import { useParams } from "@solidjs/router";
import { createQuery } from "@tanstack/solid-query";
import { Show } from "solid-js";
import { HeurekaReview } from "../components/order/HeurekaReview.tsx";
import { LabelCash } from "../components/order/LabelCash.tsx";
import { OrderHeader } from "../components/order/OrderHeader.tsx";
import {
  afterDelivery,
  Customer,
  Delivery,
  Documents,
  Items,
  Payment,
  Refunds,
  Shipments,
  Timeline,
} from "../components/order/OrderSections.tsx";
import { RefundException } from "../components/order/RefundException.tsx";
import { useHashTarget, viewMoney } from "../components/order/shared.tsx";
import { TakenByStaff } from "../components/order/TakenByStaff.tsx";
import { WaitingChange } from "../components/order/WaitingChange.tsx";
import { WithdrawalList } from "../components/order/WithdrawalList.tsx";
import { QueryState } from "../components/Page.tsx";
import { t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { useOpenRecord } from "../lib/assistant.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { orderSteps, type ProblemState, problemState } from "../lib/orders.ts";
import { problemText, ResolveOrderException, TransferLink } from "./PaymentExceptions.tsx";

const problemTones: Record<ProblemState, Tone> = {
  to_return: "turn",
  by_hand: "turn",
  on_its_way: "info",
  returned: "success",
};

export default function OrderDetail() {
  const params = useParams();
  const query = createQuery(() => ({
    queryKey: tenantKey("order", params.id),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/orders/{id}", {
          params: { header: tenantHeader(), path: { id: params.id ?? "" } },
        }),
      ),
    refetchOnWindowFocus: "always",
    refetchInterval: (q) => {
      if (q.state.data?.invoices.some((invoice) => !invoice.pdf_ready)) return 5_000;
      return q.state.data?.order.payment.change ? 15_000 : false;
    },
  }));
  const { can } = useMembership();
  const steps = (data: Schemas["AdminOrder"]) => orderSteps(data, can("admin"));
  useHashTarget(() => query.data);
  useOpenRecord(() => {
    const order = query.data?.order;
    return (
      order && {
        page: "orders",
        id: order.id,
        label: t("assistant.order", { number: order.number }),
      }
    );
  });
  return (
    <Show
      when={!query.isError && query.data}
      fallback={<QueryState query={query}>{() => null}</QueryState>}
    >
      {(data) => (
        <Show keyed when={JSON.stringify(tenantKey("order-view", data().order.id))}>
          {(_identity) => (
            <>
              <OrderHeader data={data()} onRefresh={() => void query.refetch()} />
              <div class="grid grid-cols-[minmax(0,1fr)] gap-4 @4xl:grid-cols-[minmax(0,1fr)_20rem] @4xl:grid-rows-[auto_1fr] @4xl:items-start">
                <div class="contents min-w-0 flex-col gap-4 @xl:flex">
                  <Show when={data().exception_money}>
                    {(money) => (
                      <Alert
                        tone={problemTones[problemState(money())]}
                        title={problemText(data().order, money())}
                        actions={
                          can("admin") && problemState(money()) !== "on_its_way" ? (
                            <>
                              <Show when={problemState(money()) === "to_return"}>
                                <RefundException
                                  main={!steps(data()).next && !steps(data()).returning}
                                  orderId={data().order.id}
                                  amount={viewMoney(money().to_return)}
                                />
                              </Show>
                              <ResolveOrderException
                                orderId={data().order.id}
                                state={problemState(money())}
                                text={problemText(data().order, money())}
                              />
                            </>
                          ) : undefined
                        }
                      >
                        {problemState(money()) === "by_hand" && (
                          <TransferLink number={data().order.number} />
                        )}
                      </Alert>
                    )}
                  </Show>
                  <LabelCash data={data()} />
                  <TakenByStaff data={data()} />
                  <WaitingChange data={data()} />
                  <Show when={data().order.notes}>
                    {(note) => (
                      <Alert tone="info" title={t("orders.customerNote")}>
                        <p class="whitespace-pre-wrap break-words">{note()}</p>
                      </Alert>
                    )}
                  </Show>
                  <Items data={data()} />
                  <Show when={data().shipments.length}>
                    <Shipments data={data()} />
                  </Show>
                  <Show when={data().withdrawals.length}>
                    <Card class={afterDelivery} title={t("fulfillment.withdrawals")} padding="none">
                      <WithdrawalList order={data().order} items={data().withdrawals} />
                    </Card>
                  </Show>
                  <Show when={data().refunds.length}>
                    <Refunds data={data()} />
                  </Show>
                </div>
                <aside class="contents min-w-0 gap-4 @xl:grid @xl:grid-cols-2 @xl:items-start @4xl:col-start-2 @4xl:row-span-2 @4xl:row-start-1 @4xl:grid-cols-1">
                  <Customer data={data()} />
                  <Delivery data={data()} />
                  <Payment data={data()} cash={steps(data()).cash} />
                  <Show when={data().invoices.length}>
                    <Documents data={data()} />
                  </Show>
                  <Show when={data().heureka}>
                    {(report) => <HeurekaReview report={report()} />}
                  </Show>
                </aside>
                <Timeline data={data()} />
              </div>
            </>
          )}
        </Show>
      )}
    </Show>
  );
}
