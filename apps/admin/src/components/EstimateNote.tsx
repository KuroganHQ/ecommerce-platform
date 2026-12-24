import { Alert } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { Show } from "solid-js";
import { locale, say, t } from "../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../lib/api.ts";
import { estimateMessage } from "../lib/experiments.ts";
import { tenantKey } from "../lib/me.ts";
import { QueryState } from "./Page.tsx";

export function EstimateNote() {
  const estimate = createQuery(() => ({
    queryKey: tenantKey("experiment-estimate"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/experiments/estimate", { params: { header: tenantHeader() } })),
  }));
  return (
    <QueryState query={estimate}>
      {(e) => (
        <>
          <Alert tone={e.weeks && !e.fits ? "warning" : "info"}>
            {say(estimateMessage(e, locale()))}
          </Alert>
          <Show when={e.weeks}>
            <p class="text-sm text-muted-foreground">{t("experiments.estimate.how")}</p>
          </Show>
        </>
      )}
    </QueryState>
  );
}
