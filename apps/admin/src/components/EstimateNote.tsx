import { Alert } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { Show } from "solid-js";
import { locale, say, t } from "../i18n/index.ts";
import { formatNumber } from "../lib/analytics.ts";
import { api, tenantHeader, unwrap } from "../lib/api.ts";
import { estimateMessage } from "../lib/experiments.ts";
import { tenantKey } from "../lib/me.ts";
import { QueryState } from "./Page.tsx";

export const estimateQuery = () => ({
  queryKey: tenantKey("experiment-estimate"),
  queryFn: () =>
    unwrap(api.GET("/admin/v1/experiments/estimate", { params: { header: tenantHeader() } })),
});

export function EstimateNote() {
  const estimate = createQuery(estimateQuery);
  return (
    <QueryState query={estimate}>
      {(e) => {
        const said = () => estimateMessage(e, locale());
        return (
          <Alert tone={e.fits ? "info" : "warning"} title={say(said().title)}>
            <p>{say(said().body)}</p>
            <Show when={e.weeks}>
              <p class="pt-1 text-muted-foreground">
                {t("experiments.estimate.how", {
                  buyers: formatNumber(e.buyers, locale()),
                  days: formatNumber(e.days, locale()),
                })}
              </p>
            </Show>
          </Alert>
        );
      }}
    </QueryState>
  );
}
