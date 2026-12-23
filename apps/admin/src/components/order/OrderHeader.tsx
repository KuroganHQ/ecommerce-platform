import {
  Badge,
  Button,
  buttonClass,
  Dialog,
  Icon,
  Menu,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { createMutation } from "@tanstack/solid-query";
import { createSignal, createUniqueId, Show } from "solid-js";
import { formatDateTime, t } from "../../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { needsRefundIban } from "../../lib/fulfillment.ts";
import { useMembership } from "../../lib/me.ts";
import { type OrderStep, orderSteps, paymentState, shippingState } from "../../lib/orders.ts";
import { ApiProblem } from "../CheckoutSettings.tsx";
import { PageHeader } from "../Page.tsx";
import { RefundDialog, RefundResult } from "./RefundDialog.tsx";
import { useFulfillmentRefresh } from "./shared.tsx";
import { WithdrawalActions } from "./WithdrawalList.tsx";

const asks = ["create_label", "collect", "remit", "returned_to_sender", "cancel"] as const;
type Question = (typeof asks)[number];
const question = (step: OrderStep): Question | undefined => asks.find((ask) => ask === step);

const stepLabel = (step: OrderStep) => t(`orders.steps.${step}`);

const tenders = ["cash", "card"] as const;
const collectors = ["carrier", "merchant"] as const;

export function OrderHeader(props: { data: Schemas["AdminOrder"] }) {
  const refresh = useFulfillmentRefresh();
  const { can } = useMembership();
  const [asked, setAsked] = createSignal<Question>();
  const [refunding, setRefunding] = createSignal(false);
  const [weight, setWeight] = createSignal("");
  const [reason, setReason] = createSignal("");
  const [iban, setIban] = createSignal("");
  const [tender, setTender] = createSignal<(typeof tenders)[number]>("cash");
  const [collector, setCollector] = createSignal<(typeof collectors)[number]>("carrier");
  const [payout, setPayout] = createSignal("");
  const [outcome, setOutcome] = createSignal<Schemas["RefundOutcome"]>();
  const order = () => props.data.order;
  const steps = () => orderSteps(props.data, can("admin"));
  const facts = () => ({
    status: order().status,
    fulfillment_status: order().fulfillment_status,
    payment_status: order().payment.status,
    payment_method: order().payment.method,
  });
  const customer = () => (order().billing_address ?? order().shipping_address)?.name;
  const openWithdrawal = () => props.data.withdrawals.find((w) => w.status === "open");

  const run = createMutation(() => ({
    mutationFn: async (step: Exclude<OrderStep, "refund">) => {
      const params = { header: tenantHeader(), path: { id: order().id } };
      switch (step) {
        case "start_processing":
          return unwrap(api.POST("/admin/v1/orders/{id}/processing", { params }));
        case "create_label":
          return unwrap(
            api.POST("/admin/v1/orders/{id}/shipment", {
              params,
              body: { weight_g: weight().trim() ? Number(weight()) : undefined },
            }),
          );
        case "cancel_label":
          return unwrap(api.DELETE("/admin/v1/orders/{id}/shipment", { params }));
        case "ship":
          return unwrap(api.POST("/admin/v1/orders/{id}/ship", { params }));
        case "deliver":
          return unwrap(api.POST("/admin/v1/orders/{id}/deliver", { params }));
        case "returned_to_sender":
          return unwrap(api.POST("/admin/v1/orders/{id}/returned-to-sender", { params }));
        case "cod_deliver":
          return unwrap(api.POST("/admin/v1/orders/{id}/cod/deliver", { params }));
        case "collect":
          return unwrap(
            api.POST("/admin/v1/orders/{id}/cod/collect", {
              params,
              body: { tender: tender(), collector: collector() },
            }),
          );
        case "remit":
          return unwrap(
            api.POST("/admin/v1/orders/{id}/cod/remit", {
              params,
              body: { note: payout().trim() || null },
            }),
          );
        case "cancel": {
          const result = await unwrap(
            api.POST("/admin/v1/orders/{id}/cancel", {
              params,
              body: {
                reason: reason().trim() || null,
                iban: iban().replace(/\s/g, "").toUpperCase() || null,
              },
            }),
          );
          setOutcome(result.refund ?? undefined);
          return result;
        }
      }
    },
    onSuccess: () => {
      setAsked(undefined);
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
      void refresh();
    },
  }));
  const start = (step: OrderStep) => {
    run.reset();
    const ask = question(step);
    if (step === "refund") setRefunding(true);
    else if (!ask) run.mutate(step);
    else {
      setWeight("");
      setReason("");
      setIban("");
      setPayout("");
      setAsked(ask);
    }
  };
  const validWeight = () =>
    !weight().trim() ||
    (/^\d+$/.test(weight()) && Number(weight()) > 0 && Number(weight()) <= 2147483647);
  const requireIban = () =>
    needsRefundIban(order().payment.method) &&
    ["paid", "partially_refunded"].includes(order().payment.status);
  const formId = createUniqueId();
  const confirmation = (): string | undefined => {
    switch (asked()) {
      case "cancel":
        return t("fulfillment.cancelConfirm");
      case "returned_to_sender":
        return t("fulfillment.returnedConfirm");
      case "collect":
        return t("orders.collectHint");
      case "remit":
        return t("orders.remitHint");
      default:
        return undefined;
    }
  };
  return (
    <>
      <PageHeader
        title={t("assistant.order", { number: order().number })}
        back={{ href: "/orders", label: t("orders.title") }}
        description={
          <span class="flex flex-wrap items-center gap-x-3 gap-y-1.5">
            <span class="flex gap-1.5">
              <Badge tone={paymentState(facts()).tone}>
                {t(`paymentStatuses.${paymentState(facts()).key}`)}
              </Badge>
              <Badge tone={shippingState(facts()).tone}>
                {t(`shippingStates.${shippingState(facts()).key}`)}
              </Badge>
            </span>
            <span>
              <Show when={customer()}>{(name) => <>{name()} · </>}</Show>
              {formatDateTime(order().placed_at)}
            </span>
          </span>
        }
        actions={
          <>
            <Show when={steps().also}>
              {(step) => (
                <Button disabled={run.isPending} onClick={() => start(step())}>
                  {stepLabel(step())}
                </Button>
              )}
            </Show>
            <Show
              when={steps().next}
              fallback={
                <Show when={openWithdrawal()}>
                  {(withdrawal) => <WithdrawalActions main withdrawal={withdrawal()} />}
                </Show>
              }
            >
              {(step) => (
                <Button variant="confirm" loading={run.isPending} onClick={() => start(step())}>
                  {stepLabel(step())}
                </Button>
              )}
            </Show>
            <Show when={steps().more.length}>
              <Menu
                triggerLabel={t("orders.moreActions")}
                triggerClass={buttonClass()}
                trigger={
                  <>
                    <span class="hidden @xl:inline">{t("orders.moreActions")}</span>
                    <Icon name="chevron-down" class="hidden @xl:block" />
                    <Icon name="ellipsis_v" class="@xl:hidden" />
                  </>
                }
                items={steps().more.map((step) => ({
                  label: stepLabel(step),
                  onSelect: () => start(step),
                  disabled: run.isPending,
                  danger: step === "cancel",
                  separatorBefore: step === "cancel" && steps().more.length > 1,
                }))}
              />
            </Show>
          </>
        }
      />
      <div class="mb-4 grid gap-3 empty:hidden">
        <Show when={!asked()}>
          <ApiProblem error={run.error} />
        </Show>
        <Show when={outcome()}>{(result) => <RefundResult result={result()} />}</Show>
      </div>
      <Show when={refunding()}>
        <RefundDialog order={order()} onClose={() => setRefunding(false)} />
      </Show>
      <Dialog
        open={asked() !== undefined}
        onOpenChange={(open) => !open && !run.isPending && setAsked(undefined)}
        title={stepLabel(asked() ?? "create_label")}
        description={confirmation()}
        size="sm"
        footer={
          <>
            <Button disabled={run.isPending} onClick={() => setAsked(undefined)}>
              {asked() === "cancel" ? t("orders.keepOrder") : t("common.cancel")}
            </Button>
            <Button
              type="submit"
              form={formId}
              variant={asked() === "cancel" ? "danger" : "confirm"}
              loading={run.isPending}
              disabled={asked() === "create_label" && !validWeight()}
            >
              {stepLabel(asked() ?? "create_label")}
            </Button>
          </>
        }
      >
        <form
          id={formId}
          class="grid gap-4 empty:hidden"
          onSubmit={(event) => {
            event.preventDefault();
            const step = asked();
            if (!step || run.isPending) return;
            if (step === "create_label" && !validWeight()) return;
            if (step === "cancel" && requireIban() && !iban().trim()) return;
            run.mutate(step);
          }}
        >
          <Show when={asked() === "create_label"}>
            <TextField
              label={t("fulfillment.weight")}
              description={t("orders.weightHint")}
              type="number"
              value={weight()}
              onChange={setWeight}
              error={!validWeight() && t("fulfillment.weightInvalid")}
              ref={(el) => {
                el.min = "1";
                el.step = "1";
              }}
            />
          </Show>
          <Show when={asked() === "collect"}>
            <SelectField
              label={t("pay.tender")}
              value={tender()}
              options={tenders.map((v) => ({ value: v, label: t(`tenders.${v}`) }))}
              onChange={(v) => setTender(tenders.find((x) => x === v) ?? "cash")}
            />
            <SelectField
              label={t("pay.collector")}
              value={collector()}
              options={collectors.map((v) => ({ value: v, label: t(`collectors.${v}`) }))}
              onChange={(v) => setCollector(collectors.find((x) => x === v) ?? "carrier")}
            />
          </Show>
          <Show when={asked() === "remit"}>
            <TextField
              label={t("pay.remitNote")}
              value={payout()}
              onChange={setPayout}
              maxLength={500}
            />
          </Show>
          <Show when={asked() === "cancel"}>
            <TextField
              label={t("fulfillment.reason")}
              multiline
              value={reason()}
              onChange={setReason}
              maxLength={2000}
            />
            <Show when={requireIban()}>
              <TextField
                label={t("fulfillment.iban")}
                required
                value={iban()}
                onChange={setIban}
                maxLength={42}
              />
            </Show>
          </Show>
          <ApiProblem error={run.error} />
        </form>
      </Dialog>
    </>
  );
}
