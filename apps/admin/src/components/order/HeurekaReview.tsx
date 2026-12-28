import { Badge, Card, linkClass } from "@platform/ui";
import { A } from "@solidjs/router";
import { Show } from "solid-js";
import { formatDateTime, t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import { siteName, statusTones } from "../../lib/heureka.ts";
import { useMembership } from "../../lib/me.ts";
import { afterDelivery } from "./OrderSections.tsx";

export function HeurekaReview(props: { report: Schemas["HeurekaOrder"] }) {
  const { can } = useMembership();
  const site = () => siteName(props.report.country);
  return (
    <Card class={afterDelivery} title={t("heureka.orderTitle")}>
      <div class="grid gap-2 text-sm">
        <div>
          <Badge tone={statusTones[props.report.status]}>
            {t(`heureka.status_${props.report.status}`)}
          </Badge>
        </div>
        <p>{t(`heureka.why_${props.report.status}`, { site: site() })}</p>
        <p class="figures text-xs text-muted-foreground">
          {formatDateTime(props.report.updated_at)}
        </p>
        <Show when={props.report.status === "wrong_key" && can("admin")}>
          <A class={linkClass} href="/settings/heureka">
            {t("heureka.openSettings")}
          </A>
        </Show>
      </div>
    </Card>
  );
}
