import { Badge, Button, buttonClass, Collapse, Dialog, Icon, Menu, showToast } from "@platform/ui";
import { A, useNavigate } from "@solidjs/router";
import { createMutation } from "@tanstack/solid-query";
import { createSignal, For, Index, Show } from "solid-js";
import { formatDate, formatDateTime, plural, t } from "../../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { useMembership } from "../../lib/me.ts";
import { daysLeft } from "../../lib/orders.ts";
import { ApiProblem } from "../CheckoutSettings.tsx";
import { FulfillmentState, Picture, useFulfillmentRefresh } from "./shared.tsx";

type Withdrawal = Schemas["Withdrawal"];

export function Deadline(props: { withdrawal: Withdrawal }) {
  const left = () => daysLeft(props.withdrawal.refund_due_at);
  return (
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
          <Badge tone="error">
            {left() < 0 ? plural("withdrawals.daysLate", -left()) : t("fulfillment.overdue")}
          </Badge>
        }
      >
        <Badge tone={left() > 3 ? "neutral" : "warning"}>
          {left() > 0 ? plural("withdrawals.daysLeft", left()) : t("withdrawals.dueToday")}
        </Badge>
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

export function WithdrawalList(props: { items: Withdrawal[]; inOrder?: boolean }) {
  return (
    <ul class="divide-y divide-border">
      <Index each={props.items}>
        {(withdrawal) => (
          <li>
            <article class="grid gap-3 px-4 py-3 text-sm @3xl:grid-cols-[minmax(0,1fr)_9rem_13rem] @3xl:items-start @3xl:gap-6">
              <div class="grid min-w-0 gap-2">
                <p>
                  <Show when={!props.inOrder}>
                    <A
                      class="font-semibold text-heading hover:text-accent-700 hover:underline"
                      href={`/orders/${withdrawal().order_id}`}
                    >
                      {t("assistant.order", { number: withdrawal().order_number })}
                    </A>
                    <span class="break-words">
                      {" · "}
                      {withdrawal().customer_name ?? withdrawal().email}
                    </span>
                  </Show>
                  <span class="block text-muted-foreground">
                    {t("withdrawals.declaredOn", { date: formatDate(withdrawal().declared_at) })} ·{" "}
                    {backText(withdrawal())}
                  </span>
                </p>
                <Show when={withdrawal().late}>
                  <p>
                    <Badge tone="warning">{t("fulfillment.late")}</Badge>
                  </p>
                </Show>
                <ul class="grid gap-2">
                  <For each={withdrawal().lines}>
                    {(line) => (
                      <li class="flex items-center gap-3">
                        <Picture image={line.image} />
                        <span class="min-w-0">
                          <span class="text-heading">
                            <span class="figures font-semibold">{line.quantity} ×</span> {line.name}
                          </span>
                          <span class="block text-xs text-muted-foreground">
                            {line.options_label}
                          </span>
                        </span>
                      </li>
                    )}
                  </For>
                </ul>
                <Collapse summary={t("withdrawals.details")}>
                  <Details withdrawal={withdrawal()} />
                </Collapse>
              </div>
              <div class="flex flex-wrap items-center gap-x-3 gap-y-1 @3xl:flex-col @3xl:items-end">
                <Show
                  when={withdrawal().amount}
                  fallback={
                    <span class="text-muted-foreground @3xl:text-right">
                      {t("withdrawals.notPaid")}
                    </span>
                  }
                >
                  {(amount) => (
                    <span class="figures text-base font-semibold text-heading">
                      {amount().formatted}
                    </span>
                  )}
                </Show>
                <Deadline withdrawal={withdrawal()} />
              </div>
              <WithdrawalActions withdrawal={withdrawal()} inOrder={props.inOrder} />
            </article>
          </li>
        )}
      </Index>
    </ul>
  );
}

function Details(props: { withdrawal: Withdrawal }) {
  return (
    <div class="grid gap-3 pb-2">
      <dl class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 [&_dd]:break-words [&_dt]:text-muted-foreground">
        <dt>{t("customers.email")}</dt>
        <dd>{props.withdrawal.email}</dd>
        <Show when={props.withdrawal.delivered_at}>
          {(at) => (
            <>
              <dt>{t("orderStatuses.delivered")}</dt>
              <dd>{formatDateTime(at())}</dd>
            </>
          )}
        </Show>
        <dt>{t("fulfillment.refundDue")}</dt>
        <dd>{formatDateTime(props.withdrawal.refund_due_at)}</dd>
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

type Action = "receive" | "proof" | "refund";

export function WithdrawalActions(props: {
  withdrawal: Withdrawal;
  main?: boolean;
  inOrder?: boolean;
}) {
  const refresh = useFulfillmentRefresh();
  const navigate = useNavigate();
  const { can } = useMembership();
  const [asked, setAsked] = createSignal<Action>();
  const back = () =>
    Boolean(props.withdrawal.goods_received_at || props.withdrawal.return_proof_at);
  const amount = () => props.withdrawal.amount?.formatted;
  const next = (): Action | undefined => {
    if (props.withdrawal.status === "open" && back())
      return can("admin") && amount() ? "refund" : undefined;
    return props.withdrawal.goods_received_at ? undefined : "receive";
  };
  const more = (): Action[] => {
    if (props.withdrawal.status !== "open") return [];
    if (!back()) return ["proof"];
    return props.withdrawal.goods_received_at ? [] : ["receive"];
  };
  const label = (action: Action) =>
    action === "refund"
      ? t("withdrawals.refund", { amount: amount() ?? "" })
      : t(`fulfillment.${action}`);
  const confirmation = (action: Action) => {
    if (action !== "refund") return t(`withdrawals.confirm.${action}`);
    return props.withdrawal.iban
      ? t("withdrawals.confirm.refundTo", { iban: props.withdrawal.iban })
      : t("withdrawals.confirm.refund");
  };
  const mutation = createMutation(() => ({
    mutationFn: async (action: Action) => {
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
        title: outcome
          ? t("fulfillment.refundResult", { amount: outcome.plan.amount.formatted })
          : t("common.saved"),
        closeLabel: t("common.close"),
      });
      void refresh();
    },
  }));
  const open = (action: Action) => {
    mutation.reset();
    setAsked(action);
  };
  const items = () => [
    ...more().map((action) => ({ label: label(action), onSelect: () => open(action) })),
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
      <Show when={next()}>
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
