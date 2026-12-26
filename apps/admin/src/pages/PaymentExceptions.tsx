import {
  Badge,
  Button,
  buttonClass,
  Card,
  Dialog,
  EmptyState,
  type FilterField,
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
import { createFilteredList, FilteredList } from "../components/FilteredList.tsx";
import { daysField, optionsField } from "../components/filter-fields.tsx";
import { RefundException } from "../components/order/RefundException.tsx";
import { adminMoney, customerName, useHashTarget, viewMoney } from "../components/order/shared.tsx";
import { PageHeader } from "../components/Page.tsx";
import { formatDate, formatDateTime, locale, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { PAYMENT_PROBLEMS, paymentExceptionFilter } from "../lib/money-filter.ts";
import {
  acceptEffect,
  cancelledOutcome,
  type ProblemState,
  paymentState,
  problemState,
} from "../lib/orders.ts";
import { orderSide, TxOrigin } from "./BankTransactions.tsx";

export function problemText(
  order: Pick<Schemas["OrderView"], "exception" | "status">,
  money: Schemas["ExceptionMoney"],
): string {
  const unpaid = order.status === "cancelled" || order.status === "pending";
  const late = unpaid ? "late_payment" : "late_change";
  const kind = order.exception === "duplicate_payment" ? "duplicate_payment" : late;
  const onItsWay =
    money.on_its_way.amount_minor > 0
      ? t("pay.onItsWay", { amount: viewMoney(money.on_its_way) })
      : undefined;
  switch (problemState(money)) {
    case "to_return":
      return [t(`pay.problem.${kind}`, { amount: viewMoney(money.to_return) }), onItsWay]
        .filter(Boolean)
        .join(" ");
    case "by_hand":
      return t(`pay.byHand.${kind}`, { amount: viewMoney(money.to_return) });
    default:
      return onItsWay ?? t(`pay.returned.${kind}`, { amount: viewMoney(money.amount) });
  }
}

export const TransferLink = (props: { number: string }) => (
  <A class={linkClass} href={`/payments/bank?q=${props.number}`}>
    {t("pay.seeTransfer")}
  </A>
);

function txProblem(tx: Schemas["BankTransaction"]): string {
  const order = tx.order_number ?? tx.variable_symbol ?? "";
  if (!tx.reason || tx.reason === "manual") return t(`txStatuses.${tx.status}`);
  const effect = acceptEffect(tx);
  if (tx.reason === "amount_short" || tx.reason === "amount_over") {
    if (effect.key === "to_return")
      return tx.order_status === "cancelled"
        ? t("pay.problem.order_cancelled", { order, amount: viewTx(tx) })
        : t("pay.problem.already_paid", { order, amount: viewTx(tx) });
    if (effect.key === "full") return t("pay.problem.completes", { order, received: received(tx) });
    return t(`pay.problem.amount_${effect.key}`, {
      order,
      difference: adminMoney(effect.minor, tx.currency),
    });
  }
  return t(`pay.problem.${tx.reason}`, { order, amount: viewTx(tx) });
}

const viewTx = (tx: Schemas["BankTransaction"]) => adminMoney(tx.amount_minor, tx.currency);
const received = (tx: Schemas["BankTransaction"]) => orderSide(tx, tx.received_minor);

const groups = ["needs_you", "waiting", "to_close"] as const;

const groupOf = (order: Schemas["AdminOrderSummary"]): (typeof groups)[number] => {
  const state = order.exception_money ? problemState(order.exception_money) : "to_return";
  if (state === "on_its_way") return "waiting";
  return state === "returned" ? "to_close" : "needs_you";
};

const rowClass =
  "grid gap-3 px-4 sm:px-5 py-3 text-sm @4xl:grid-cols-[minmax(0,1fr)_10rem_21rem] @4xl:items-start @4xl:gap-6";
const amountClass = "figures text-base font-semibold text-heading @4xl:text-right";

/**
 * The payment exceptions queue (WP11): bank transfers that paid nothing automatically and
 * orders holding money they cannot keep (late or duplicate payments, A10).
 */
export default function PaymentExceptions() {
  const transaction = /^#tx-([\da-f-]{36})$/.exec(useLocation().hash)?.[1];
  const list = createFilteredList({
    name: "payment-exceptions",
    read: paymentExceptionFilter,
    load: async (filter) => {
      const found = await unwrap(
        api.GET("/admin/v1/payment-exceptions", {
          params: { header: tenantHeader(), query: { ...filter, transaction } },
        }),
      );
      return { ...found, items: [...found.orders, ...found.bank_transactions] };
    },
    refetchOnMount: "always",
  });
  const { filter, change, first } = list;
  useHashTarget(first);
  const fields: readonly FilterField[] = [
    optionsField(
      { id: "kind", label: "pay.problemKind" },
      () => PAYMENT_PROBLEMS.map((value) => ({ value, label: t(`paymentProblems.${value}`) })),
      () => filter().kind,
      (kind) => change({ kind }),
    ),
    daysField(
      { id: "day", label: "pay.problemDay" },
      () => [filter().from, filter().to],
      (from, to) => change({ from, to }),
    ),
  ];
  const all = () => (first()?.total ?? 0) <= list.rows().length;
  return (
    <>
      <PageHeader title={t("pay.exceptionsTitle")} description={t("pay.exceptionsDesc")} />
      <FilteredList
        list={list}
        cards
        fields={fields}
        total={first()?.total}
        count={(n) => plural("pay.problemCount", n)}
        summary={<Show when={!all()}>. {t("pay.newestOnly")}</Show>}
        file="payment-exceptions.csv"
        save={() =>
          api.POST("/admin/v1/payment-exceptions/export", {
            params: { header: tenantHeader() },
            body: { locale: locale(), filter: filter() },
            parseAs: "blob",
          })
        }
        empty={
          <EmptyState
            icon="check-circle"
            title={t("pay.noExceptions")}
            description={t("pay.noExceptionsDesc")}
          />
        }
        noMatch={{ title: t("pay.noProblemMatches") }}
      >
        <div class="grid gap-6">
          <For each={groups}>
            {(group) => {
              const orders = () => (first()?.orders ?? []).filter((o) => groupOf(o) === group);
              const transfers = () =>
                group === "needs_you" ? (first()?.bank_transactions ?? []) : [];
              return (
                <Show when={orders().length || transfers().length}>
                  <Card
                    labelledBy={`exceptions-${group}`}
                    title={t(`pay.groups.${group}`)}
                    count={all() ? orders().length + transfers().length : undefined}
                    padding="none"
                  >
                    <ul class="divide-y divide-border">
                      <For each={orders()}>{(o) => <OrderCase order={o} />}</For>
                      <For each={transfers()}>{(tx) => <TransferCase tx={tx} />}</For>
                    </ul>
                  </Card>
                </Show>
              );
            }}
          </For>
        </div>
      </FilteredList>
    </>
  );
}

function OrderCase(props: { order: Schemas["AdminOrderSummary"] }) {
  return (
    <li>
      <article id={`order-${props.order.id}`} class={rowClass} data-testid="exception-order">
        <div class="min-w-0">
          <p>
            <A
              class="font-semibold text-heading hover:text-accent-700 hover:underline"
              href={`/orders/${props.order.id}`}
            >
              {t("assistant.order", { number: props.order.number })}
            </A>
            <span class="break-words">
              {" · "}
              {customerName(props.order.customer_name, props.order.email)}
            </span>
          </p>
          <Show when={props.order.exception_money}>
            {(money) => (
              <p>
                {problemText(props.order, money())}{" "}
                <Show when={problemState(money()) === "by_hand"}>
                  <TransferLink number={props.order.number} />
                </Show>
              </p>
            )}
          </Show>
          <p class="text-muted-foreground">
            {t("orders.placedOn", { date: formatDateTime(props.order.placed_at) })}
          </p>
        </div>
        <Show when={props.order.exception_money}>
          {(money) => (
            <>
              <p class={amountClass}>{viewMoney(money().amount)}</p>
              <div class="flex flex-wrap gap-2 @4xl:justify-end">
                <Show when={problemState(money()) === "to_return"}>
                  <RefundException orderId={props.order.id} amount={viewMoney(money().to_return)} />
                </Show>
                <ResolveOrderException
                  orderId={props.order.id}
                  state={problemState(money())}
                  text={problemText(props.order, money())}
                />
              </div>
            </>
          )}
        </Show>
      </article>
    </li>
  );
}

function TransferCase(props: { tx: Schemas["BankTransaction"] }) {
  const goesBack = () =>
    props.tx.reason === "already_paid" || acceptEffect(props.tx).key === "to_return";
  return (
    <li>
      <article id={`tx-${props.tx.id}`} class={rowClass} data-testid="bank-tx">
        <div class="min-w-0">
          <p class="flex flex-wrap items-center gap-2">
            <span class="font-semibold text-heading">{txProblem(props.tx)}</span>
            <Badge tone="turn">{t(`txStatuses.${props.tx.status}`)}</Badge>
          </p>
          <p class="break-words">
            {props.tx.counterparty_name ?? t("pay.unknownSender")}
            <span class="text-muted-foreground">
              {" · "}
              {formatDate(props.tx.booked_on)}
            </span>
          </p>
          <TxOrigin tx={props.tx} />
          <Show when={props.tx.message}>
            {(message) => (
              <p class="break-words">
                {t("pay.message")}: {message()}
              </p>
            )}
          </Show>
          <Show when={props.tx.note}>
            {(note) => (
              <p class="break-words">
                {t("pay.note")}: {note()}
              </p>
            )}
          </Show>
          <Show when={props.tx.order_id}>
            <A class={linkClass} href={`/orders/${props.tx.order_id}`}>
              {t("pay.openOrder", { number: props.tx.order_number ?? "" })}
            </A>
          </Show>
        </div>
        <div class="@4xl:text-right">
          <p class={amountClass}>{viewTx(props.tx)}</p>
          <Show when={props.tx.expected_minor != null && !goesBack()}>
            <p class="figures text-xs text-muted-foreground">
              {t("pay.expected", { amount: orderSide(props.tx, props.tx.expected_minor ?? 0) })}
            </p>
          </Show>
          <Show when={props.tx.received_minor > 0 && !goesBack()}>
            <p class="figures text-xs text-muted-foreground">
              {t("pay.otherTransfers", { amount: received(props.tx) })}
            </p>
          </Show>
        </div>
        <ResolveTransaction tx={props.tx} />
      </article>
    </li>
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
              disabled={asked() === "assign" && target()?.total.currency !== props.tx.currency}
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
    if (key === "to_return")
      return t("pay.problem.already_paid", {
        order: props.order.number,
        amount: viewTx(props.tx),
      });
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
      <Show
        when={props.order.total.currency === props.tx.currency}
        fallback={<p>{t("pay.otherCurrency")}</p>}
      >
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
