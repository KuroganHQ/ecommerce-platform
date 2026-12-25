import { Alert } from "@platform/ui";
import { Show } from "solid-js";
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
