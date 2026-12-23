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
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Show } from "solid-js";
import { ApiProblem } from "../components/CheckoutSettings.tsx";
import { RefundException } from "../components/order/RefundException.tsx";
import { customerName, useHashTarget } from "../components/order/shared.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { formatDate, formatDateTime, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { shopMoney } from "../lib/orders.ts";
import { TxOrigin } from "./BankTransactions.tsx";

export function problemText(
  exception: string | null | undefined,
  money: Schemas["ExceptionMoney"],
): string {
  const kind = exception === "duplicate_payment" ? "duplicate_payment" : "late_payment";
  return money.to_return.amount_minor > 0
    ? t(`pay.problem.${kind}`, { amount: money.to_return.formatted })
    : t(`pay.returned.${kind}`, { amount: money.amount.formatted });
}

const difference = (tx: Schemas["BankTransaction"]) =>
  shopMoney(Math.abs(tx.amount_minor - (tx.expected_minor ?? 0)), tx.currency);

function txProblem(tx: Schemas["BankTransaction"]): string {
  const order = tx.order_number ?? tx.variable_symbol ?? "";
  if (!tx.reason || tx.reason === "manual") return t(`txStatuses.${tx.status}`);
  return t(`pay.problem.${tx.reason}`, {
    order,
    difference: difference(tx),
  });
}

const rowClass =
  "grid gap-3 px-4 py-3 text-sm @4xl:grid-cols-[minmax(0,1fr)_10rem_18rem] @4xl:items-start @4xl:gap-6";
const amountClass = "figures text-base font-semibold text-heading @4xl:text-right";

/**
 * The payment exceptions queue (WP11): bank transfers that paid nothing automatically and
 * orders holding money they cannot keep (late or duplicate payments, A10).
 */
export default function PaymentExceptions() {
  const query = createQuery(() => ({
    queryKey: tenantKey("payment-exceptions"),
    refetchOnMount: "always",
    queryFn: () =>
      unwrap(api.GET("/admin/v1/payment-exceptions", { params: { header: tenantHeader() } })),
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
                  count={data.orders.length}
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
                                {(money) => <p>{problemText(o.exception, money())}</p>}
                              </Show>
                              <p class="text-muted-foreground">
                                {t("orders.placedOn", { date: formatDateTime(o.placed_at) })}
                              </p>
                            </div>
                            <p class={amountClass}>{o.exception_money?.amount.formatted}</p>
                            <div class="flex flex-wrap gap-2 @4xl:justify-end">
                              <Show when={o.exception_money?.to_return.amount_minor}>
                                <RefundException
                                  orderId={o.id}
                                  amount={o.exception_money?.to_return.formatted ?? ""}
                                />
                              </Show>
                              <ResolveOrderException orderId={o.id} />
                            </div>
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
                  count={data.bank_transactions.length}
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
                              <p class={amountClass}>{shopMoney(tx.amount_minor, tx.currency)}</p>
                              <Show when={tx.expected_minor != null}>
                                <p class="figures text-xs text-muted-foreground">
                                  {t("pay.expected", {
                                    amount: shopMoney(tx.expected_minor ?? 0, tx.currency),
                                  })}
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
  const effect = (action: Schemas["ResolveAction"]) =>
    action === "accept"
      ? t(props.tx.status === "partial" ? "pay.confirm.acceptShort" : "pay.confirm.acceptOver", {
          difference: difference(props.tx),
          total: shopMoney(props.tx.expected_minor ?? 0, props.tx.currency),
        })
      : t(`pay.confirm.${action}`);
  const formId = createUniqueId();
  return (
    <Show when={can("admin")}>
      <div class="flex items-center gap-2 @4xl:justify-end">
        <Button variant="confirm" category="secondary" onClick={() => open(first)}>
          {t(`pay.${first}`)}
        </Button>
        <Menu
          triggerLabel={t("common.actions")}
          triggerClass={buttonClass({ category: "tertiary", iconOnly: true })}
          trigger={<Icon name="ellipsis_v" />}
          items={others.map((action) => ({
            label: t(`pay.${action}`),
            onSelect: () => open(action),
          }))}
        />
      </div>
      <Dialog
        open={asked() !== undefined}
        onOpenChange={(isOpen) => !isOpen && !resolve.isPending && setAsked(undefined)}
        title={t(`pay.${asked() ?? first}`)}
        description={effect(asked() ?? first)}
        size="sm"
        footer={
          <>
            <Button disabled={resolve.isPending} onClick={() => setAsked(undefined)}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" form={formId} variant="confirm" loading={resolve.isPending}>
              {t(`pay.${asked() ?? first}`)}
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

export function ResolveOrderException(props: { orderId: string }) {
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
  return (
    <Show when={can("admin")}>
      <Button onClick={() => setOpen(true)}>{t("pay.resolve")}</Button>
      <Dialog
        open={open()}
        onOpenChange={setOpen}
        title={t("pay.resolve")}
        description={t("pay.resolveHint")}
        size="sm"
        footer={
          <>
            <Button onClick={() => setOpen(false)}>{t("common.cancel")}</Button>
            <Button type="submit" form={formId} variant="confirm" loading={resolve.isPending}>
              {t("pay.resolve")}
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
