import { Alert } from "@platform/ui";
import { Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import { paymentEmail } from "../../lib/new-order.ts";

export function TakenByStaff(props: { data: Schemas["AdminOrder"] }) {
  return (
    <Show when={paymentEmail(props.data)}>
      {(sent) => (
        <Alert tone="info" title={t(`newOrder.sent.${sent()}`, { email: props.data.order.email })}>
          <p>{t("newOrder.termsSent")}</p>
        </Alert>
      )}
    </Show>
  );
}
