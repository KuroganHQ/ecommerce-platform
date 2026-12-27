import {
  Badge,
  Button,
  buttonClass,
  Collapse,
  Dialog,
  Icon,
  linkClass,
  Menu,
  showToast,
} from "@platform/ui";
import { A, useNavigate } from "@solidjs/router";
import { createMutation } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Match, Show, Switch } from "solid-js";
import { formatDate, formatDateTime, plural, t } from "../../i18n/index.ts";
import { shopDay } from "../../lib/analytics.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { useMembership } from "../../lib/me.ts";
import {
  daysLate,
  daysLeft,
  returnTone,
  type WithdrawalStep,
  withdrawalSteps,
} from "../../lib/orders.ts";
import { ApiProblem } from "../CheckoutSettings.tsx";
import { RefundDialog, refundResultText } from "./RefundDialog.tsx";
import {
  customerName,
  FulfillmentState,
  lateText,
  Picture,
  useFulfillmentRefresh,
  viewMoney,
} from "./shared.tsx";

type Withdrawal = Schemas["Withdrawal"];

export function Deadline(props: { withdrawal: Withdrawal }) {
  const left = () => daysLeft(props.withdrawal.refund_due_at);
  const tone = () => {
    const tone = returnTone(props.withdrawal);
    return tone === "neutral" && left() <= 3 ? "warning" : tone;
  };
  return (
    <Show when={props.withdrawal.status !== "open" || props.withdrawal.owed}>
      <Show
        when={props.withdrawal.status === "open"}
        fallback={
          <Badge tone="success">
            {props.withdrawal.refunded_at
              ? t("withdrawals.refundedOn", { date: formatDate(props.withdrawal.refunded_at) })
              : t("fulfillment.states.refunded")}
          </Badge>
        }
      >
        <Show
          when={!props.withdrawal.overdue}
          fallback={
            <Badge tone={tone()}>{lateText(daysLate(props.withdrawal.refund_due_at))}</Badge>
          }
        >
          <Badge tone={tone()}>
            {left() > 0 ? plural("withdrawals.daysLeft", left()) : t("withdrawals.dueToday")}
          </Badge>
        </Show>
      </Show>
    </Show>
  );
}

const backText = (w: Withdrawal) => {
  if (w.goods_received_at)
    return t("withdrawals.goodsBack", { date: formatDate(w.goods_received_at) });
  if (w.return_proof_at) return t("withdrawals.proofBack", { date: formatDate(w.return_proof_at) });
  return t("withdrawals.goodsAwaited");
};

export function WithdrawalList(props: { items: Withdrawal[]; order?: Schemas["OrderView"] }) {
  return (
    <ul class="divide-y divide-border">
      <For each={props.items.map((w) => w.id)}>
        {(id) => (
          <Show when={props.items.find((w) => w.id === id)}>
            {(withdrawal) => (
              <li>
                <Row withdrawal={withdrawal()} order={props.order} />
              </li>
            )}
          </Show>
        )}
      </For>
    </ul>
  );
}

function Row(props: { withdrawal: Withdrawal; order?: Schemas["OrderView"] }) {
  const { can } = useMembership();
  const [refunding, setRefunding] = createSignal<Schemas["RefundInput"]>();
  const rest = () =>
    props.order &&
    can("admin") &&
    (props.withdrawal.goods_received_at || props.withdrawal.return_proof_at)
      ? props.withdrawal.rest
      : undefined;
  return (
    <article class="grid gap-3 px-4 sm:px-5 py-3 text-sm @3xl:grid-cols-[minmax(0,1fr)_12rem_16rem] @3xl:grid-rows-[auto_1fr] @3xl:gap-x-6">
      <div class="min-w-0">
        <p>
          <Show when={!props.order}>
            <A
              class="font-semibold text-heading hover:text-accent-700 hover:underline"
              href={`/orders/${props.withdrawal.order_id}`}
            >
              {t("assistant.order", { number: props.withdrawal.order_number })}
            </A>
            <span class="break-words">
              {" · "}
              {customerName(props.withdrawal.customer_name, props.withdrawal.email)}
            </span>
          </Show>
          <span class="block text-muted-foreground">
            {t("withdrawals.declaredOn", { date: formatDate(props.withdrawal.declared_at) })} ·{" "}
            {backText(props.withdrawal)}
          </span>
        </p>
        <Show when={props.withdrawal.late}>
          <p class="mt-1">
            <Badge tone="warning">{t("fulfillment.late")}</Badge>
          </p>
        </Show>
      </div>
      <div class="flex flex-wrap items-center gap-x-3 gap-y-1 @3xl:row-span-2 @3xl:flex-col @3xl:items-end @3xl:justify-self-end @3xl:text-right">
        <Money withdrawal={props.withdrawal} inOrder={Boolean(props.order)} />
      </div>
      <div class="@3xl:row-span-2 @3xl:text-right">
        <Show when={rest()}>
          {(chosen) => (
            <Button variant="confirm" category="secondary" onClick={() => setRefunding(chosen())}>
              {chosen().lines?.length
                ? plural(
                    "withdrawals.refundRemaining",
                    chosen().lines?.reduce((sum, line) => sum + line.quantity, 0) ?? 0,
                  )
                : t("withdrawals.refundCharges")}
            </Button>
          )}
        </Show>
        <WithdrawalActions withdrawal={props.withdrawal} inOrder={Boolean(props.order)} />
      </div>
      <div class="grid min-w-0 content-start gap-2 @3xl:col-start-1 @3xl:row-start-2">
        <ul class="grid gap-2">
          <For each={props.withdrawal.lines}>
            {(line) => (
              <li class="flex items-center gap-3">
                <Picture image={line.image} />
                <span class="min-w-0">
                  <span class="text-heading">
                    <span class="figures font-semibold">{line.quantity} ×</span> {line.name}
                  </span>
                  <span class="block text-xs text-muted-foreground">{line.options_label}</span>
                </span>
              </li>
            )}
          </For>
        </ul>
        <Collapse summary={t("withdrawals.details")}>
          <Details withdrawal={props.withdrawal} />
        </Collapse>
      </div>
      <Show when={refunding()}>
        {(chosen) => (
          <Show when={props.order}>
            {(order) => (
              <RefundDialog
                order={order()}
                chosen={chosen()}
                onClose={() => setRefunding(undefined)}
              />
            )}
          </Show>
        )}
      </Show>
    </article>
  );
}

const figure = "figures text-base font-semibold text-heading";

function Money(props: { withdrawal: Withdrawal; inOrder?: boolean }) {
  const { can } = useMembership();
  const pieces = () => props.withdrawal.lines.reduce((sum, line) => sum + line.quantity, 0);
  const left = () => pieces() - props.withdrawal.refunded_elsewhere;
  const onItsWay = () => props.withdrawal.refund_on_its_way;
  const failed = () => props.withdrawal.refund_failed;
  const refunded = () => props.withdrawal.refunded_elsewhere - onItsWay() - failed();
  const order = () => (props.inOrder ? "" : `/orders/${props.withdrawal.order_id}`);
  const amount = () => (
    <Show when={props.withdrawal.amount}>
      {(amount) => (
        <>
          <span class={figure}>{viewMoney(amount())}</span>
          <Deadline withdrawal={props.withdrawal} />
        </>
      )}
    </Show>
  );
  const count = (done: number) => ({ done, total: pieces() });
  const forWhat = (done: number) =>
    done > 0 ? t("withdrawals.forPieces", count(done)) : t("withdrawals.forCharges");
  return (
    <Switch>
      <Match when={props.withdrawal.refund === "nothing_left"}>
        <span class="text-balance">
          <Show when={refunded() > 0}>{t("withdrawals.partlyRefunded", count(refunded()))} </Show>
          {t("withdrawals.nothingLeft")}
        </span>
      </Match>
      <Match
        when={
          props.withdrawal.failed_amount ||
          (props.withdrawal.refunded_elsewhere &&
            (props.withdrawal.amount || onItsWay() + failed() > 0))
        }
      >
        <Show when={props.withdrawal.failed_amount}>
          {(minor) => (
            <p class="basis-full text-balance">
              <span class="block text-xs text-muted-foreground">
                {t("withdrawals.failedRefund")}
              </span>
              <span class={figure}>{viewMoney(minor())}</span>{" "}
              <Show when={!props.withdrawal.amount}>
                <Deadline withdrawal={props.withdrawal} />{" "}
              </Show>
              {forWhat(failed())}{" "}
              <A class={linkClass} href={`${order()}#refunds`}>
                {t(can("admin") ? "withdrawals.tryAgain" : "withdrawals.seeRefunds")}
              </A>
            </p>
          )}
        </Show>
        <Show when={props.withdrawal.amount}>
          {(minor) => (
            <p class="basis-full text-balance">
              <span class="block text-xs text-muted-foreground">
                {t("withdrawals.stillToRefund")}
              </span>
              <span class={figure}>{viewMoney(minor())}</span>{" "}
              <Deadline withdrawal={props.withdrawal} /> {forWhat(left())}{" "}
              <Show when={!props.inOrder}>
                <A class={linkClass} href={order()}>
                  {t("withdrawals.refundRest")}
                </A>
              </Show>
            </p>
          )}
        </Show>
        <p class="basis-full text-balance empty:hidden">
          <Show when={refunded() > 0}>{t("withdrawals.partlyRefunded", count(refunded()))} </Show>
          <Show when={onItsWay() > 0}>{t("withdrawals.partlyOnItsWay", count(onItsWay()))} </Show>
          <Show when={!props.inOrder && !props.withdrawal.amount && failed() === 0}>
            <A class={linkClass} href={order()}>
              {t("withdrawals.seeRefunds")}
            </A>
          </Show>
        </p>
      </Match>
      <Match when={props.withdrawal.amount}>{amount()}</Match>
      <Match when={props.withdrawal.refund === "already_refunded"}>
        <span>
          {t("withdrawals.alreadyRefunded")}{" "}
          <A class={linkClass} href={`${order()}#refunds`}>
            {t("withdrawals.seeRefunds")}
          </A>
        </span>
      </Match>
      <Match when={props.withdrawal.refund === "not_paid"}>
        <span class="text-balance text-muted-foreground">{t("withdrawals.notPaid")}</span>
      </Match>
    </Switch>
  );
}

function Details(props: { withdrawal: Withdrawal }) {
  return (
    <div class="grid gap-3 pb-2">
      <dl class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 [&_dd]:break-words [&_dt]:text-muted-foreground">
        <dt>{t("customers.email")}</dt>
        <dd>{customerName(undefined, props.withdrawal.email)}</dd>
        <Show when={props.withdrawal.delivered_at}>
          {(at) => (
            <>
              <dt>{t("orderStatuses.delivered")}</dt>
              <dd>{formatDateTime(at())}</dd>
            </>
          )}
        </Show>
        <dt>{t("fulfillment.refundDue")}</dt>
        <dd>{formatDate(`${shopDay(props.withdrawal.refund_due_at)}T12:00`)}</dd>
        <Show when={props.withdrawal.iban}>
          <dt>{t("fulfillment.iban")}</dt>
          <dd class="figures">{props.withdrawal.iban}</dd>
        </Show>
        <Show when={props.withdrawal.note}>
          <dt>{t("orders.customerNote")}</dt>
          <dd class="whitespace-pre-wrap">{props.withdrawal.note}</dd>
        </Show>
        <For each={props.withdrawal.lines}>
          {(line) => (
            <>
              <dt>{line.sku}</dt>
              <dd>
                <FulfillmentState value={line.status} />
              </dd>
            </>
          )}
        </For>
      </dl>
      <div>
        <h3 class="font-semibold text-heading">{t("fulfillment.declaration")}</h3>
        <p class="max-w-prose whitespace-pre-wrap break-words">{props.withdrawal.declaration}</p>
      </div>
    </div>
  );
}

export function WithdrawalActions(props: {
  withdrawal: Withdrawal;
  main?: boolean;
  inOrder?: boolean;
}) {
  const refresh = useFulfillmentRefresh();
  const navigate = useNavigate();
  const { can } = useMembership();
  const [asked, setAsked] = createSignal<WithdrawalStep>();
  const steps = () => withdrawalSteps(props.withdrawal, can("admin"));
  const amount = () => props.withdrawal.amount && viewMoney(props.withdrawal.amount);
  const label = (action: WithdrawalStep) =>
    action === "refund"
      ? t("withdrawals.refund", { amount: amount() ?? "" })
      : t(`fulfillment.${action}`);
  const confirmation = (action: WithdrawalStep) => {
    if (action !== "refund") return t(`withdrawals.confirm.${action}`);
    return props.withdrawal.iban
      ? t("withdrawals.confirm.refundTo", { iban: props.withdrawal.iban })
      : t("withdrawals.confirm.refund");
  };
  const mutation = createMutation(() => ({
    mutationFn: async (action: WithdrawalStep) => {
      const params = { header: tenantHeader(), path: { id: props.withdrawal.id } };
      if (action === "refund")
        return unwrap(api.POST("/admin/v1/withdrawals/{id}/refund", { params }));
      if (action === "receive")
        await unwrap(api.POST("/admin/v1/withdrawals/{id}/receive", { params }));
      else await unwrap(api.POST("/admin/v1/withdrawals/{id}/proof", { params }));
      return null;
    },
    onSuccess: (outcome) => {
      setAsked(undefined);
      showToast({
        title: outcome ? refundResultText(outcome) : t("common.saved"),
        closeLabel: t("common.close"),
      });
      void refresh();
    },
  }));
  createEffect(() => {
    const action = asked();
    if (action && action !== steps().next && !steps().more.includes(action)) setAsked(undefined);
  });
  const open = (action: WithdrawalStep) => {
    mutation.reset();
    setAsked(action);
  };
  const items = () => [
    ...steps().more.map((action) => ({ label: label(action), onSelect: () => open(action) })),
    ...(props.inOrder
      ? []
      : [
          {
            label: t("orders.open"),
            onSelect: () => navigate(`/orders/${props.withdrawal.order_id}`),
          },
        ]),
  ];
  return (
    <div class="flex items-center gap-2 @3xl:justify-end">
      <Show when={steps().next}>
        {(action) => (
          <Button
            variant="confirm"
            category={props.main ? "primary" : "secondary"}
            disabled={mutation.isPending}
            onClick={() => open(action())}
          >
            {label(action())}
          </Button>
        )}
      </Show>
      <Show when={!props.main && items().length}>
        <Menu
          triggerLabel={t("withdrawals.moreFor", { number: props.withdrawal.order_number })}
          triggerClass={buttonClass({ category: "tertiary", iconOnly: true })}
          trigger={<Icon name="ellipsis_v" />}
          items={items()}
        />
      </Show>
      <Dialog
        open={asked() !== undefined}
        onOpenChange={(isOpen) => !isOpen && !mutation.isPending && setAsked(undefined)}
        size="sm"
        title={label(asked() ?? "receive")}
        description={confirmation(asked() ?? "receive")}
        footer={
          <>
            <Button disabled={mutation.isPending} onClick={() => setAsked(undefined)}>
              {t("common.cancel")}
            </Button>
            <Button
              variant="confirm"
              loading={mutation.isPending}
              onClick={() => {
                const action = asked();
                if (action) mutation.mutate(action);
              }}
            >
              {label(asked() ?? "receive")}
            </Button>
          </>
        }
      >
        <ApiProblem error={mutation.error} />
      </Dialog>
    </div>
  );
}
