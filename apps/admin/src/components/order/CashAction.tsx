import { Button, Dialog, SelectField, showToast, TextField } from "@platform/ui";
import { createMutation } from "@tanstack/solid-query";
import { createSignal, createUniqueId, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import type { CashStep } from "../../lib/orders.ts";
import { ApiProblem } from "../CheckoutSettings.tsx";
import { LabelCash } from "./LabelCash.tsx";
import { useFulfillmentRefresh } from "./shared.tsx";

const tenders = ["cash", "card"] as const;
const collectors = ["carrier", "merchant"] as const;

export function CashAction(props: { data: Schemas["AdminOrder"]; step: CashStep; main?: boolean }) {
  const refresh = useFulfillmentRefresh();
  const [asked, setAsked] = createSignal<CashStep>();
  const [tender, setTender] = createSignal<(typeof tenders)[number]>("cash");
  const [collector, setCollector] = createSignal<(typeof collectors)[number]>("carrier");
  const [payout, setPayout] = createSignal("");
  const step = () => asked() ?? props.step;
  const save = createMutation(() => ({
    mutationFn: (step: CashStep) => {
      const params = { header: tenantHeader(), path: { id: props.data.order.id } };
      return step === "collect"
        ? unwrap(
            api.POST("/admin/v1/orders/{id}/cod/collect", {
              params,
              body: { tender: tender(), collector: collector() },
            }),
          )
        : unwrap(
            api.POST("/admin/v1/orders/{id}/cod/remit", {
              params,
              body: { note: payout().trim() || null },
            }),
          );
    },
    onSuccess: () => {
      setAsked(undefined);
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
      void refresh();
    },
  }));
  const formId = createUniqueId();
  return (
    <>
      <Button
        variant={props.main ? "confirm" : "default"}
        size={props.main ? "medium" : "small"}
        onClick={() => {
          save.reset();
          setPayout("");
          const left = ["shipped", "delivered"].includes(props.data.order.status);
          setCollector(left ? "carrier" : "merchant");
          setAsked(props.step);
        }}
      >
        {t(`orders.steps.${props.step}`)}
      </Button>
      <Dialog
        open={asked() !== undefined}
        onOpenChange={(open) => !open && !save.isPending && setAsked(undefined)}
        size="sm"
        title={t(`orders.steps.${step()}`)}
        description={step() === "collect" ? t("orders.collectHint") : t("orders.remitHint")}
        footer={
          <>
            <Button disabled={save.isPending} onClick={() => setAsked(undefined)}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" form={formId} variant="confirm" loading={save.isPending}>
              {t(`orders.steps.${step()}`)}
            </Button>
          </>
        }
      >
        <form
          id={formId}
          class="grid gap-4"
          onSubmit={(event) => {
            event.preventDefault();
            if (!save.isPending) save.mutate(step());
          }}
        >
          <Show
            when={step() === "collect"}
            fallback={
              <TextField
                label={t("pay.remitNote")}
                value={payout()}
                onChange={setPayout}
                maxLength={500}
              />
            }
          >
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
            <Show when={collector() === "merchant"}>
              <LabelCash data={props.data} saving />
            </Show>
          </Show>
          <ApiProblem error={save.error} />
        </form>
      </Dialog>
    </>
  );
}
