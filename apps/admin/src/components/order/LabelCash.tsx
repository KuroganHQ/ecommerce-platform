import { Alert } from "@platform/ui";
import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import { labelCashAdvice } from "../../lib/orders.ts";
import { viewMoney } from "./shared.tsx";

export function LabelCash(props: { data: Schemas["AdminOrder"]; saving?: boolean }) {
  return (
    <Show when={(props.saving || props.data.label_cash?.too_much) && props.data.label_cash}>
      {(label) => {
        const cash = () => label().cash;
        const title = () => {
          const known = cash();
          return known
            ? t("orders.labelCash.collects", { amount: viewMoney(known) })
            : t("orders.labelCash.unknown");
        };
        return (
          <Alert tone="warning" title={title()}>
            <p>{t(labelCashAdvice(props.data, Boolean(props.saving)))}</p>
          </Alert>
        );
      }}
    </Show>
  );
}

/** Screen readers announce only what changes in a region they already know: the text comes later. */
export function LabelCashReadOut(props: { data: Schemas["AdminOrder"]; show: boolean }) {
  const [known, setKnown] = createSignal(false);
  onMount(() => {
    const timer = setTimeout(() => setKnown(true), 100);
    onCleanup(() => clearTimeout(timer));
  });
  return (
    <div role="status" class="empty:-mt-4">
      <Show when={known() && props.show}>
        <LabelCash data={props.data} saving />
      </Show>
    </div>
  );
}
