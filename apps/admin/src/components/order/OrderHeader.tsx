import {
  Badge,
  Button,
  buttonClass,
  Checkbox,
  Dialog,
  Icon,
  Menu,
  SelectField,
  showToast,
  TextField,
  type Tone,
} from "@platform/ui";
import { createMutation } from "@tanstack/solid-query";
import { createMemo, createSignal, createUniqueId, Show } from "solid-js";
import { formatDateTime, t } from "../../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { needsRefundIban } from "../../lib/fulfillment.ts";
import { useMembership } from "../../lib/me.ts";
import {
  type CashStep,
  dpdLabel,
  labelProblemOf,
  lockOf,
  type OrderStep,
  orderSteps,
  PARCEL_SIZES,
  type ParcelSize,
  paidLabel,
  paymentState,
  returnTone,
  shippingState,
  waitsFor,
} from "../../lib/orders.ts";
import { ApiProblem } from "../CheckoutSettings.tsx";
import { PageHeader } from "../Page.tsx";
import { CashAction } from "./CashAction.tsx";
import { RefundDialog, RefundResult, unconfirmed } from "./RefundDialog.tsx";
import { customerName, LabelDownload, labelReady, useFulfillmentRefresh } from "./shared.tsx";
import { WithdrawalActions } from "./WithdrawalList.tsx";

const asks = ["create_label", "cancel_label", "returned_to_sender", "cancel"] as const;
type Question = (typeof asks)[number];
const question = (step: OrderStep): Question | undefined => asks.find((ask) => ask === step);

const stepLabel = (step: OrderStep) => t(`orders.steps.${step}`);

const isCash = (step: OrderStep): step is CashStep => step === "collect" || step === "remit";

export function OrderHeader(props: { data: Schemas["AdminOrder"]; onRefresh: () => void }) {
  const refresh = useFulfillmentRefresh();
  const { can } = useMembership();
  const [asked, setAsked] = createSignal<Question>();
  const [refunding, setRefunding] = createSignal(false);
  const [weight, setWeight] = createSignal("");
  const [size, setSize] = createSignal<ParcelSize>();
  const [lookedAt, setLookedAt] = createSignal<string>();
  const [reason, setReason] = createSignal("");
  const [iban, setIban] = createSignal("");
  const [cancelled, setCancelled] = createSignal<Schemas["RefundOutcome"]>();
  const outcome = () => {
    const made = cancelled();
    const now = props.data.refunds.find((refund) => refund.id === made?.refund.id);
    return made && unconfirmed(made) && now && now.status !== "pending" ? undefined : made;
  };
  const order = () => props.data.order;
  const steps = createMemo(() => orderSteps(props.data, can("admin")));
  const cashStep = () => {
    const { next } = steps();
    return next && isCash(next) ? next : undefined;
  };
  const parcelStep = () => {
    const { next } = steps();
    return next && !isCash(next) ? next : undefined;
  };
  const facts = () => ({
    status: order().status,
    fulfillment_status: order().fulfillment_status,
    payment_status: order().payment.status,
    payment_method: order().payment.method,
  });
  const customer = () =>
    customerName((order().billing_address ?? order().shipping_address)?.name, order().email);
  const returnState = (): { key: "waiting" | "refund"; tone: Tone } | undefined => {
    const open = props.data.withdrawals.filter((w) => w.status === "open");
    const to_refund = open.some((w) => w.to_refund);
    const tone = returnTone({ overdue: open.some((w) => w.overdue), to_refund });
    if (to_refund) return { key: "refund", tone };
    return open.some((w) => !w.goods_received_at) ? { key: "waiting", tone } : undefined;
  };

  const blocker = () => props.data.shipments.find((s) => s.blocks_new_label);
  const blocking = () => blocker()?.carrier_ref ?? undefined;
  const lock = () => lockOf(blocker()?.carrier ?? "");
  const run = createMutation(() => ({
    mutationFn: async (step: Exclude<OrderStep, "refund" | CashStep>) => {
      const params = { header: tenantHeader(), path: { id: order().id } };
      switch (step) {
        case "start_processing":
          return unwrap(api.POST("/admin/v1/orders/{id}/processing", { params }));
        case "create_label":
          return unwrap(
            api.POST("/admin/v1/orders/{id}/shipment", {
              params,
              body: {
                weight_g: weight().trim() ? Number(weight()) : undefined,
                parcel_size: size(),
                confirmed_parcel: lookedAt(),
              },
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
          setCancelled(result.refund ?? undefined);
          return result;
        }
      }
    },
    onSuccess: () => {
      setAsked(undefined);
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
      void refresh();
    },
    onError: (error) => {
      const problem = labelProblemOf(error);
      if (problem && !(problem.startsWith("cancelled_label_") && asked() === "create_label"))
        setAsked(undefined);
      void refresh();
    },
  }));
  const start = (step: Exclude<OrderStep, CashStep>) => {
    run.reset();
    const ask = step === "cancel_label" && !paid() && !dpd() ? undefined : question(step);
    if (step === "refund") setRefunding(true);
    else if (!ask) run.mutate(step);
    else {
      setWeight("");
      setSize(undefined);
      setLookedAt(undefined);
      setReason("");
      setIban("");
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
  const keep = () => {
    if (asked() === "cancel") return t("orders.keepOrder");
    return asked() === "cancel_label" ? t("orders.keepLabel") : t("common.cancel");
  };
  const paid = () => paidLabel(props.data.shipments);
  const dpd = () => dpdLabel(props.data.shipments);
  const mayCreate = () => validWeight() && lookedAt() === blocking();
  const confirmation = (): string | undefined => {
    const label = paid();
    const parcel = dpd();
    const maybe = parcel
      ? t("fulfillment.dpdLabelStays", { parcel })
      : label && t("fulfillment.maybePaidLabel", { parcel: label.parcel });
    switch (asked()) {
      case "create_label":
        return blocking() && !run.error
          ? t(`errors.${lock()}`, { parcel: blocking() ?? "" })
          : undefined;
      case "cancel_label":
        return label?.certain ? t("fulfillment.paidLabelConfirm") : maybe;
      case "cancel":
        return [
          t("fulfillment.cancelConfirm"),
          label?.certain ? t("fulfillment.paidLabelStays") : maybe,
        ]
          .filter(Boolean)
          .join(" ");
      case "returned_to_sender":
        return t("fulfillment.returnedConfirm");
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
            <span class="flex flex-wrap gap-1.5">
              <Badge tone={paymentState(facts()).tone}>
                {t(`paymentStatuses.${paymentState(facts()).key}`)}
              </Badge>
              <Badge tone={shippingState(facts()).tone}>
                {t(`shippingStates.${shippingState(facts()).key}`)}
              </Badge>
              <Show when={returnState()}>
                {(state) => <Badge tone={state().tone}>{t(`returnStates.${state().key}`)}</Badge>}
              </Show>
            </span>
            <Show when={waitsFor(order())}>
              {(waits) => (
                <span class="text-balance">
                  {t(waits()[0], { date: formatDateTime(waits()[1]) })}
                </span>
              )}
            </Show>
            <span>
              {customer()} · {formatDateTime(order().placed_at)}
            </span>
          </span>
        }
        actions={
          <>
            <Show keyed when={steps().returning}>
              {(id) => (
                <Show when={props.data.withdrawals.find((w) => w.id === id)}>
                  {(withdrawal) => <WithdrawalActions main withdrawal={withdrawal()} />}
                </Show>
              )}
            </Show>
            <Show when={parcelStep() === "ship" && props.data.shipments.some(labelReady)}>
              <div class="@max-xl:order-last">
                <LabelDownload orderId={order().id} />
              </div>
            </Show>
            <Show when={parcelStep()}>
              {(step) => (
                <Button variant="confirm" loading={run.isPending} onClick={() => start(step())}>
                  {stepLabel(step())}
                </Button>
              )}
            </Show>
            <Show keyed when={cashStep()}>
              {(step) => <CashAction main data={props.data} step={step} />}
            </Show>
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
              items={[
                ...steps().more.flatMap((step) =>
                  step === "cancel"
                    ? []
                    : [
                        {
                          label: stepLabel(step),
                          onSelect: () => start(step),
                          disabled: run.isPending,
                        },
                      ],
                ),
                { label: t("orders.refresh"), onSelect: () => props.onRefresh() },
                ...(steps().more.includes("cancel")
                  ? [
                      {
                        label: stepLabel("cancel"),
                        onSelect: () => start("cancel"),
                        disabled: run.isPending,
                        danger: true,
                        separatorBefore: true,
                      },
                    ]
                  : []),
              ]}
            />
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
              {keep()}
            </Button>
            <Button
              type="submit"
              form={formId}
              variant={asked() === "cancel" ? "danger" : "confirm"}
              loading={run.isPending}
              disabled={asked() === "create_label" && !mayCreate()}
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
            if (step === "create_label" && !mayCreate()) return;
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
            <Show when={order().shipping?.carrier.startsWith("inpost_") && !paid()}>
              <SelectField
                label={t("fulfillment.parcelSize")}
                value={size() ?? ""}
                options={[
                  { value: "", label: t("fulfillment.usualParcelSize") },
                  ...PARCEL_SIZES.map((s) => ({ value: s, label: t(`modules.parcelSizes.${s}`) })),
                ]}
                onChange={(v) => setSize(PARCEL_SIZES.find((s) => s === v))}
              />
            </Show>
            <Show when={blocking()}>
              {(parcel) => (
                <Checkbox
                  label={t(
                    lock() === "cancelled_label_still_valid"
                      ? "fulfillment.dpdLabelDestroyed"
                      : "fulfillment.lookedAtInPost",
                    { parcel: parcel() },
                  )}
                  checked={lookedAt() === parcel()}
                  onChange={(yes) => setLookedAt(yes ? parcel() : undefined)}
                />
              )}
            </Show>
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
                description={t("orderItems.ibanHint")}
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
