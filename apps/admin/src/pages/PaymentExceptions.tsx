import {
  Badge,
  Button,
  buttonClass,
  Card,
  Dialog,
  EmptyState,
  Icon,
  linkClass,
  Menu,
  showToast,
  TextField,
} from "@platform/ui";
import { A, useLocation } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, createUniqueId, For, onCleanup, Show } from "solid-js";
import { ApiProblem } from "../components/CheckoutSettings.tsx";
import { RefundException } from "../components/order/RefundException.tsx";
import { adminMoney, customerName, useHashTarget } from "../components/order/shared.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { formatDate, formatDateTime, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import {
  acceptEffect,
  cancelledOutcome,
  type ProblemState,
  paymentState,
  problemState,
} from "../lib/orders.ts";
import { orderSide, TxOrigin } from "./BankTransactions.tsx";

type Money = Schemas["MoneyView"];

export function problemText(
  exception: string | null | undefined,
  money: Schemas["ExceptionMoney"],
  show: (money: Money) => string,
): string {
  const kind = exception === "duplicate_payment" ? "duplicate_payment" : "late_payment";
  const onItsWay =
    money.on_its_way.amount_minor > 0
      ? t("pay.onItsWay", { amount: show(money.on_its_way) })
      : undefined;
  switch (problemState(money)) {
    case "to_return":
      return [t(`pay.problem.${kind}`, { amount: show(money.to_return) }), onItsWay]
        .filter(Boolean)
        .join(" ");
    case "by_hand":
      return t(`pay.byHand.${kind}`, { amount: show(money.to_return) });
    default:
      return onItsWay ?? t(`pay.returned.${kind}`, { amount: show(money.amount) });
  }
}

export const TransferLink = (props: { number: string }) => (
  <A class={linkClass} href={`/payments/bank?q=${props.number}`}>
    {t("pay.seeTransfer")}
  </A>
);

const viewMoney = (money: Money) => adminMoney(money.amount_minor, money.currency);

function txProblem(tx: Schemas["BankTransaction"]): string {
  const order = tx.order_number ?? tx.variable_symbol ?? "";
  if (!tx.reason || tx.reason === "manual") return t(`txStatuses.${tx.status}`);
  const effect = acceptEffect(tx);
  if (tx.reason === "amount_short" || tx.reason === "amount_over") {
    if (effect.key === "to_return")
      return tx.order_status === "cancelled"
        ? t("pay.problem.order_cancelled", { order, amount: viewTx(tx) })
        : t("pay.problem.already_paid", { order });
    if (effect.key === "full") return t("pay.problem.completes", { order, received: received(tx) });
    return t(`pay.problem.amount_${effect.key}`, {
      order,
      difference: adminMoney(effect.minor, tx.currency),
    });
  }
  return t(`pay.problem.${tx.reason}`, { order });
}

const viewTx = (tx: Schemas["BankTransaction"]) => adminMoney(tx.amount_minor, tx.currency);
const received = (tx: Schemas["BankTransaction"]) => orderSide(tx, tx.received_minor);

const known = (rows: readonly unknown[]) => (rows.length < 100 ? rows.length : undefined);

const rowClass =
  "grid gap-3 px-4 py-3 text-sm @4xl:grid-cols-[minmax(0,1fr)_10rem_21rem] @4xl:items-start @4xl:gap-6";
const amountClass = "figures text-base font-semibold text-heading @4xl:text-right";

/**
 * The payment exceptions queue (WP11): bank transfers that paid nothing automatically and
 * orders holding money they cannot keep (late or duplicate payments, A10).
 */
export default function PaymentExceptions() {
  const transaction = /^#tx-([\da-f-]{36})$/.exec(useLocation().hash)?.[1];
  const query = createQuery(() => ({
    queryKey: tenantKey("payment-exceptions", transaction ?? ""),
    refetchOnMount: "always",
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/payment-exceptions", {
          params: { header: tenantHeader(), query: { transaction } },
        }),
      ),
  }));
  useHashTarget(() => query.data);
  return (
    <>
      <PageHeader title={t("pay.exceptionsTitle")} description={t("pay.exceptionsDesc")} />
      <QueryState query={query}>
        {(data) => (
          <Show
            when={data.bank_transactions.length || data.orders.length}
            fallback={
              <EmptyState
                icon="check-circle"
                title={t("pay.noExceptions")}
                description={t("pay.noExceptionsDesc")}
              />
            }
          >
            <div class="grid gap-6">
              <Show when={data.orders.length}>
                <Card
                  labelledBy="orders-money"
                  title={t("pay.ordersWithMoney")}
                  count={known(data.orders)}
                  padding="none"
                >
                  <ul class="divide-y divide-border">
                    <For each={data.orders}>
                      {(o) => (
                        <li>
                          <article class={rowClass} data-testid="exception-order">
                            <div class="min-w-0">
                              <p>
                                <A
                                  class="font-semibold text-heading hover:text-accent-700 hover:underline"
                                  href={`/orders/${o.id}`}
                                >
                                  {t("assistant.order", { number: o.number })}
                                </A>
                                <span class="break-words">
                                  {" · "}
                                  {customerName(o.customer_name, o.email)}
                                </span>
                              </p>
                              <Show when={o.exception_money}>
                                {(money) => (
                                  <p>
                                    {problemText(o.exception, money(), viewMoney)}{" "}
                                    <Show when={problemState(money()) === "by_hand"}>
                                      <TransferLink number={o.number} />
                                    </Show>
                                  </p>
                                )}
                              </Show>
                              <p class="text-muted-foreground">
                                {t("orders.placedOn", { date: formatDateTime(o.placed_at) })}
                              </p>
                            </div>
                            <Show when={o.exception_money}>
                              {(money) => (
                                <>
                                  <p class={amountClass}>{viewMoney(money().amount)}</p>
                                  <div class="flex flex-wrap gap-2 @4xl:justify-end">
                                    <Show when={problemState(money()) === "to_return"}>
                                      <RefundException
                                        orderId={o.id}
                                        amount={viewMoney(money().to_return)}
                                      />
                                    </Show>
                                    <ResolveOrderException
                                      orderId={o.id}
                                      state={problemState(money())}
                                      text={problemText(o.exception, money(), viewMoney)}
                                    />
                                  </div>
                                </>
                              )}
                            </Show>
                          </article>
                        </li>
                      )}
                    </For>
                  </ul>
                </Card>
              </Show>
              <Show when={data.bank_transactions.length}>
                <Card
                  labelledBy="transfers"
                  title={t("pay.transfers")}
                  count={known(data.bank_transactions)}
                  padding="none"
                >
                  <ul class="divide-y divide-border">
                    <For each={data.bank_transactions}>
                      {(tx) => (
                        <li>
                          <article id={`tx-${tx.id}`} class={rowClass} data-testid="bank-tx">
                            <div class="min-w-0">
                              <p class="flex flex-wrap items-center gap-2">
                                <span class="font-semibold text-heading">{txProblem(tx)}</span>
                                <Badge tone="warning">{t(`txStatuses.${tx.status}`)}</Badge>
                              </p>
                              <p class="break-words">
                                {tx.counterparty_name ?? t("pay.unknownSender")}
                                <span class="text-muted-foreground">
                                  {" · "}
                                  {formatDate(tx.booked_on)}
                                </span>
                              </p>
                              <TxOrigin tx={tx} />
                              <Show when={tx.message}>
                                {(message) => (
                                  <p class="break-words">
                                    {t("pay.message")}: {message()}
                                  </p>
                                )}
                              </Show>
                              <Show when={tx.note}>
                                {(note) => (
                                  <p class="break-words">
                                    {t("pay.note")}: {note()}
                                  </p>
                                )}
                              </Show>
                              <Show when={tx.order_id}>
                                <A class={linkClass} href={`/orders/${tx.order_id}`}>
                                  {t("pay.openOrder", { number: tx.order_number ?? "" })}
                                </A>
                              </Show>
                            </div>
                            <div class="@4xl:text-right">
                              <p class={amountClass}>{viewTx(tx)}</p>
                              <Show when={tx.expected_minor != null}>
                                <p class="figures text-xs text-muted-foreground">
                                  {t("pay.expected", {
                                    amount: orderSide(tx, tx.expected_minor ?? 0),
                                  })}
                                </p>
                              </Show>
                              <Show when={tx.received_minor > 0}>
                                <p class="figures text-xs text-muted-foreground">
                                  {t("pay.otherTransfers", { amount: received(tx) })}
                                </p>
                              </Show>
                            </div>
                            <ResolveTransaction tx={tx} />
                          </article>
                        </li>
                      )}
                    </For>
                  </ul>
                </Card>
              </Show>
            </div>
          </Show>
        )}
      </QueryState>
    </>
  );
}

function useInvalidate() {
  const qc = useQueryClient();
  return () => {
    void qc.invalidateQueries({ queryKey: tenantKey("payment-exceptions") });
    void qc.invalidateQueries({ queryKey: tenantKey("bank-transactions") });
    void qc.invalidateQueries({ queryKey: tenantKey("orders") });
  };
}

function ResolveTransaction(props: { tx: Schemas["BankTransaction"] }) {
  const invalidate = useInvalidate();
  const { can } = useMembership();
  const actions = (): Schemas["ResolveAction"][] =>
    props.tx.status === "partial" || props.tx.status === "overpaid"
      ? ["accept", "assign", "dismiss"]
      : ["assign", "dismiss"];
  const [asked, setAsked] = createSignal<Schemas["ResolveAction"]>();
  const [number, setNumber] = createSignal("");
  const [note, setNote] = createSignal("");
  const resolve = createMutation(() => ({
    mutationFn: (action: Schemas["ResolveAction"]) =>
      unwrap(
        api.POST("/admin/v1/bank-transactions/{id}/resolve", {
          params: { header: tenantHeader(), path: { id: props.tx.id } },
          body: {
            action,
            order_number: action === "assign" ? number() : null,
            note: note().trim() || null,
          },
        }),
      ),
    onSuccess: () => {
      setAsked(undefined);
      showToast({ title: t("pay.resolved"), closeLabel: t("common.close") });
      invalidate();
    },
  }));
  const open = (action: Schemas["ResolveAction"]) => {
    resolve.reset();
    setNumber(props.tx.status === "unmatched" ? "" : (props.tx.order_number ?? ""));
    setNote("");
    setAsked(action);
  };
  const [first = "dismiss", ...others] = actions();
  const label = (action: Schemas["ResolveAction"]) => {
    if (action !== "accept") return t(`pay.${action}`);
    const { key, minor } = acceptEffect(props.tx);
    return t(`pay.acceptAs.${key}`, { amount: adminMoney(minor, props.tx.currency) });
  };
  const effect = (action: Schemas["ResolveAction"]) => {
    if (action !== "accept") return t(`pay.confirm.${action}`);
    const { key, minor } = acceptEffect(props.tx);
    return t(`pay.confirm.${key}`, {
      amount: viewTx(props.tx),
      difference: adminMoney(minor, props.tx.currency),
      received: received(props.tx),
      total: adminMoney(props.tx.expected_minor ?? 0, props.tx.currency),
    });
  };
  const orderNumber = () =>
    number()
      .trim()
      .replace(/^0+(?=\d)/, "");
  const [wanted, setWanted] = createSignal("");
  createEffect(() => {
    const typed = asked() === "assign" ? orderNumber() : "";
    const timer = setTimeout(() => setWanted(typed), 300);
    onCleanup(() => clearTimeout(timer));
  });
  const search = createQuery(() => ({
    queryKey: tenantKey("orders", "number", wanted()),
    enabled: /^\d+$/.test(wanted()),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/orders", {
          params: { header: tenantHeader(), query: { q: wanted(), limit: 100 } },
        }),
      ),
  }));
  const target = () => search.data?.items.find((order) => order.number === orderNumber());
  const formId = createUniqueId();
  return (
    <Show when={can("admin")}>
      <div class="flex items-center gap-2 @4xl:justify-end">
        <Button variant="confirm" category="secondary" onClick={() => open(first)}>
          {label(first)}
        </Button>
        <Menu
          triggerLabel={t("common.actions")}
          triggerClass={buttonClass({ category: "tertiary", iconOnly: true })}
          trigger={<Icon name="ellipsis_v" />}
          items={others.map((action) => ({
            label: label(action),
            onSelect: () => open(action),
          }))}
        />
      </div>
      <Dialog
        open={asked() !== undefined}
        onOpenChange={(isOpen) => !isOpen && !resolve.isPending && setAsked(undefined)}
        title={label(asked() ?? first)}
        description={effect(asked() ?? first)}
        size="sm"
        footer={
          <>
            <Button disabled={resolve.isPending} onClick={() => setAsked(undefined)}>
              {t("common.cancel")}
            </Button>
            <Button
              type="submit"
              form={formId}
              variant="confirm"
              loading={resolve.isPending}
              disabled={asked() === "assign" && !target()}
            >
              {label(asked() ?? first)}
            </Button>
          </>
        }
      >
        <form
          id={formId}
          class="grid gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            const action = asked();
            if (action && !resolve.isPending) resolve.mutate(action);
          }}
        >
          <Show when={asked() === "assign"}>
            <TextField
              label={t("pay.orderNumber")}
              required
              inputMode="numeric"
              value={number()}
              onChange={setNumber}
            />
            <div aria-live="polite" class="text-sm empty:hidden">
              <Show
                when={target()}
                fallback={
                  <Show when={search.isSuccess && wanted() === orderNumber()}>
                    <p>{t("pay.problem.unknown_variable_symbol", { order: wanted() })}</p>
                  </Show>
                }
              >
                {(order) => <AssignTarget order={order()} tx={props.tx} />}
              </Show>
              <ApiProblem error={search.error} />
            </div>
          </Show>
          <TextField
            label={t("pay.note")}
            description={asked() === "dismiss" ? t("pay.noteRequired") : undefined}
            required={asked() === "dismiss"}
            multiline
            maxLength={500}
            value={note()}
            onChange={setNote}
          />
          <ApiProblem error={resolve.error} />
        </form>
      </Dialog>
    </Show>
  );
}

function AssignTarget(props: {
  order: Schemas["AdminOrderSummary"];
  tx: Schemas["BankTransaction"];
}) {
  const effect = () =>
    acceptEffect({
      amount_minor: props.tx.amount_minor,
      expected_minor: props.order.total.amount_minor,
      received_minor: 0,
      order_status: props.order.status,
    });
  const amount = () => adminMoney(effect().minor, props.tx.currency);
  const said = () => {
    const { key } = effect();
    if (props.order.status === "cancelled")
      return t(`pay.cancelled.${cancelledOutcome(props.tx, props.order)}`);
    if (key === "to_return") return t("pay.problem.already_paid", { order: props.order.number });
    return key === "full" ? undefined : t(`pay.${key}`, { amount: amount() });
  };
  return (
    <>
      <p class="wrap-anywhere">
        <span class="font-semibold text-heading">
          {customerName(props.order.customer_name, props.order.email)}
        </span>
        {" · "}
        <span class="figures">{viewMoney(props.order.total)}</span>
        {" · "}
        {t(`paymentStatuses.${paymentState(props.order).key}`)}
      </p>
      <Show when={props.order.total.currency === props.tx.currency}>
        <p class="text-muted-foreground empty:hidden">{said()}</p>
      </Show>
    </>
  );
}

export function ResolveOrderException(props: {
  orderId: string;
  state: ProblemState;
  text: string;
}) {
  const invalidate = useInvalidate();
  const qc = useQueryClient();
  const { can } = useMembership();
  const [open, setOpen] = createSignal(false);
  const [note, setNote] = createSignal("");
  const resolve = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/orders/{id}/exception/resolve", {
          params: { header: tenantHeader(), path: { id: props.orderId } },
          body: { note: note() },
        }),
      ),
    onSuccess: () => {
      setOpen(false);
      showToast({ title: t("pay.resolved"), closeLabel: t("common.close") });
      invalidate();
      void qc.invalidateQueries({ queryKey: tenantKey("order", props.orderId) });
    },
  }));
  const formId = createUniqueId();
  const returned = () => props.state === "returned";
  const label = () => {
    if (returned()) return t("pay.close");
    return props.state === "by_hand" ? t("pay.resolve") : t("pay.settledElsewhere");
  };
  return (
    <Show when={can("admin") && props.state !== "on_its_way"}>
      <Button
        onClick={() => {
          resolve.reset();
          setNote(returned() ? props.text : "");
          setOpen(true);
        }}
      >
        {label()}
      </Button>
      <Dialog
        open={open()}
        onOpenChange={setOpen}
        title={label()}
        description={returned() ? t("pay.closeHint") : t("pay.resolveHint")}
        size="sm"
        footer={
          <>
            <Button onClick={() => setOpen(false)}>{t("common.cancel")}</Button>
            <Button type="submit" form={formId} variant="confirm" loading={resolve.isPending}>
              {label()}
            </Button>
          </>
        }
      >
        <form
          id={formId}
          class="grid gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            resolve.mutate();
          }}
        >
          <TextField
            label={t("pay.exceptionNote")}
            required
            multiline
            maxLength={500}
            value={note()}
            onChange={setNote}
          />
          <ApiProblem error={resolve.error} />
        </form>
      </Dialog>
    </Show>
  );
}
