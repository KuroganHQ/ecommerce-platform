import { Alert, Button, Checkbox, Dialog, TextField } from "@platform/ui";
import { createMutation } from "@tanstack/solid-query";
import {
  batch,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  For,
  onCleanup,
  Show,
} from "solid-js";
import { t } from "../../i18n/index.ts";
import { ApiError, api, type Schemas, submission, tenantHeader, unwrap } from "../../lib/api.ts";
import { needsRefundIban, type RefundForm, refundInput } from "../../lib/fulfillment.ts";
import { noAnswer } from "../../lib/order-items.ts";
import { ApiProblem } from "../CheckoutSettings.tsx";
import { useFulfillmentRefresh, viewMoney } from "./shared.tsx";

export const unconfirmed = ({ refund }: Schemas["RefundOutcome"]) =>
  refund.status === "pending" && !refund.provider_ref;

export const refundResultText = (result: Schemas["RefundOutcome"]) =>
  t(unconfirmed(result) ? "fulfillment.refundUnconfirmed" : "fulfillment.refundResult", {
    amount: viewMoney(result.plan.amount),
  });

const clearNo = (error: unknown) =>
  error instanceof ApiError && [409, 422].includes(error.status) && !noAnswer(error);

export function RefundResult(props: { result: Schemas["RefundOutcome"] }) {
  return (
    <Alert live tone={unconfirmed(props.result) ? "info" : "success"}>
      <p>{refundResultText(props.result)}</p>
      <Show when={props.result.credit_note_id}>
        <p>{t("fulfillment.creditNoteReady")}</p>
      </Show>
    </Alert>
  );
}

export function RefundDialog(props: {
  order: Schemas["OrderView"];
  chosen?: Schemas["RefundInput"];
  onClose: () => void;
}) {
  const refresh = useFulfillmentRefresh();
  const [rows, setRows] = createSignal(
    props.order.lines.flatMap((line) => {
      if (!props.chosen) return [line];
      const left = props.chosen.lines?.find((l) => l.order_line_id === line.id)?.quantity;
      return left ? [{ ...line, quantity: left }] : [];
    }),
  );
  const [form, setForm] = createSignal<RefundForm>({
    quantities: rows().map((line) => String(props.chosen ? line.quantity : 0)),
    shipping: props.chosen?.shipping ?? false,
    paymentFee: props.chosen?.payment_fee ?? false,
    reason: "",
    iban: props.chosen?.iban ?? "",
  });
  const set = (patch: Partial<RefundForm>) => setForm({ ...form(), ...patch });
  const everything = () =>
    batch(() => {
      setRows(props.order.lines);
      set({
        quantities: props.order.lines.map((line) => String(line.quantity)),
        shipping: props.order.shipping_total.amount_minor > 0,
        paymentFee: props.order.payment_fee.amount_minor > 0,
      });
    });
  const [preview, setPreview] = createSignal<{ signature: string; plan: Schemas["RefundPlan"] }>();
  const [previewError, setPreviewError] = createSignal<unknown>();
  const [previewPending, setPreviewPending] = createSignal(false);
  const [result, setResult] = createSignal<Schemas["RefundOutcome"]>();
  const [unanswered, setUnanswered] = createSignal<Schemas["RefundInput"]>();
  const submitted = submission();
  const requireIban = () => needsRefundIban(props.order.payment.method);
  const lines = () => rows().map((line) => ({ id: line.id, quantity: line.quantity }));
  const input = createMemo(() => refundInput(lines(), form(), requireIban()));
  // IBAN is required on submit, but staff can preview quantities before typing bank details.
  const previewInput = createMemo(() => refundInput(lines(), form(), false));
  const signature = () => JSON.stringify([props.order.id, previewInput()]);
  const currentPreview = () => (preview()?.signature === signature() ? preview()?.plan : undefined);
  createEffect(() => {
    const body = previewInput();
    const orderId = props.order.id;
    const key = JSON.stringify([orderId, body]);
    if (unanswered()) return;
    setPreview(undefined);
    setPreviewError(undefined);
    if (!body || result()) {
      setPreviewPending(false);
      return;
    }
    const controller = new AbortController();
    setPreviewPending(true);
    const timer = setTimeout(async () => {
      try {
        const plan = await unwrap(
          api.POST("/admin/v1/orders/{id}/refunds/preview", {
            params: { header: tenantHeader(), path: { id: orderId } },
            body,
            signal: controller.signal,
          }),
        );
        if (!controller.signal.aborted) setPreview({ signature: key, plan });
      } catch (error) {
        if (!controller.signal.aborted) setPreviewError(error);
      } finally {
        if (!controller.signal.aborted) setPreviewPending(false);
      }
    }, 350);
    onCleanup(() => {
      clearTimeout(timer);
      controller.abort();
    });
  });
  const submit = createMutation(() => ({
    mutationFn: (body: Schemas["RefundInput"]) =>
      unwrap(
        api.POST("/admin/v1/orders/{id}/refunds", {
          params: { header: submitted.header(body), path: { id: props.order.id } },
          body,
        }),
      ),
    onSuccess: (outcome) => {
      submitted.done();
      setResult(outcome);
      void refresh();
    },
    onError: (error, body) => {
      if (noAnswer(error) || (unanswered() && !clearNo(error))) return setUnanswered(body);
      submitted.done();
      setUnanswered(undefined);
    },
  }));
  const close = () => {
    if (submit.isPending) return;
    if (unanswered()) void refresh();
    props.onClose();
  };
  const formId = createUniqueId();
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && close()}
      title={t("fulfillment.refund")}
      footer={
        <Show
          when={result()}
          fallback={
            <>
              <Button disabled={submit.isPending} onClick={close}>
                {t(unanswered() ? "common.close" : "common.cancel")}
              </Button>
              <Button
                type="submit"
                form={formId}
                variant="confirm"
                loading={submit.isPending}
                disabled={!unanswered() && (!input() || !currentPreview() || previewPending())}
              >
                {t(unanswered() ? "common.retry" : "fulfillment.refund")}
              </Button>
            </>
          }
        >
          <Button onClick={props.onClose}>{t("common.close")}</Button>
        </Show>
      }
    >
      <Show
        when={result()}
        fallback={
          <form
            id={formId}
            class="grid gap-4"
            onSubmit={(event) => {
              event.preventDefault();
              const body = unanswered() ?? (currentPreview() && input());
              if (body && !submit.isPending) submit.mutate(body);
            }}
          >
            <fieldset
              disabled={submit.isPending || unanswered() !== undefined}
              class="grid min-w-0 gap-4"
            >
              <Show when={lines().some((line) => !line.id)}>
                <Alert tone="warning">{t("fulfillment.missingLineIds")}</Alert>
              </Show>
              <Show when={!props.chosen && props.order.payment.status === "paid"}>
                <div>
                  <Button size="small" onClick={everything}>
                    {t("orders.refundEverything")}
                  </Button>
                </div>
              </Show>
              <For each={rows()}>
                {(line, index) => (
                  <TextField
                    label={[line.name, line.options_label, line.sku].filter(Boolean).join(" · ")}
                    type="number"
                    inputMode="numeric"
                    value={form().quantities[index()] ?? "0"}
                    onChange={(value) =>
                      set({
                        quantities: form().quantities.map((q, i) => (i === index() ? value : q)),
                      })
                    }
                    description={t("fulfillment.quantityHint", { max: line.quantity })}
                    ref={(el) => {
                      el.min = "0";
                      el.max = String(line.quantity);
                      el.step = "1";
                    }}
                  />
                )}
              </For>
              <Show when={!props.chosen || props.chosen.shipping}>
                <Checkbox
                  label={t("orderTotals.shipping_total")}
                  checked={form().shipping}
                  onChange={(shipping) => set({ shipping })}
                  disabled={props.order.shipping_total.amount_minor === 0}
                />
              </Show>
              <Show when={!props.chosen || props.chosen.payment_fee}>
                <Checkbox
                  label={t("orderTotals.payment_fee")}
                  checked={form().paymentFee}
                  onChange={(paymentFee) => set({ paymentFee })}
                  disabled={props.order.payment_fee.amount_minor === 0}
                />
              </Show>
              <TextField
                label={t("fulfillment.reason")}
                multiline
                maxLength={2000}
                value={form().reason}
                onChange={(reason) => set({ reason })}
              />
              <TextField
                label={t("fulfillment.iban")}
                description={requireIban() ? t("orderItems.ibanHint") : undefined}
                required={requireIban()}
                value={form().iban}
                onChange={(iban) => set({ iban })}
                maxLength={42}
              />
            </fieldset>
            <div
              role="status"
              aria-live="polite"
              class="grid gap-1 rounded-md border border-border bg-subtle p-3 text-sm"
            >
              <h3 class="font-semibold text-heading">{t("fulfillment.preview")}</h3>
              <Show when={previewPending()}>{t("common.loading")}</Show>
              <Show
                when={currentPreview()}
                fallback={!previewPending() && t("fulfillment.previewHint")}
              >
                {(plan) => (
                  <>
                    <For each={plan().lines}>
                      {(line) => (
                        <p>
                          {line.name} × {line.quantity}: {viewMoney(line.amount)}
                        </p>
                      )}
                    </For>
                    <p class="figures font-semibold text-heading">
                      {t("orders.total")}: {viewMoney(plan().amount)}
                    </p>
                    <Show when={plan().limited_from}>
                      {(chosen) => (
                        <p>
                          {t("fulfillment.limitedRefund", {
                            chosen: viewMoney(chosen()),
                            amount: viewMoney(plan().amount),
                          })}
                        </p>
                      )}
                    </Show>
                    <Show when={plan().full}>
                      <p>{t("fulfillment.fullRefund")}</p>
                    </Show>
                  </>
                )}
              </Show>
            </div>
            <ApiProblem error={previewError()} />
            <Show when={unanswered()} fallback={<ApiProblem error={submit.error} />}>
              <Alert tone="error" live>
                {t("fulfillment.refundUnanswered")}
              </Alert>
            </Show>
          </form>
        }
      >
        {(outcome) => <RefundResult result={outcome()} />}
      </Show>
    </Dialog>
  );
}
