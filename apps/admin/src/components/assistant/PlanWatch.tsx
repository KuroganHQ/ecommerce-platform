import { showToast } from "@platform/ui";
import { useQueryClient } from "@tanstack/solid-query";
import { createEffect, For, untrack } from "solid-js";
import { t } from "../../i18n/index.ts";
import { type BulkPlan, dropCachedRecords, useBulkPlan } from "../../lib/ai.ts";
import { openForm, openProductChanged, runningPlans, unwatchPlan } from "../../lib/assistant.ts";
import { planFailure, planResult } from "./parts.tsx";

export function PlanWatch() {
  return <For each={runningPlans()}>{(id) => <RunningPlan id={id} />}</For>;
}

function RunningPlan(props: { id: string }) {
  const qc = useQueryClient();
  const plan = useBulkPlan(() => props.id);

  const ended = (p: BulkPlan) => {
    const failed = p.status === "failed";
    showToast({
      title: failed ? p.errors.map(planFailure).join(" ") : planResult(p),
      tone: failed ? "error" : "success",
      closeLabel: t("common.close"),
    });
    dropCachedRecords(qc, "product", openForm("product") ? "leave to form" : "refetch");
    openProductChanged();
    unwatchPlan(p.id);
  };
  createEffect(() => {
    const p = plan.data;
    if (p?.status === "applied" || p?.status === "failed") untrack(() => ended(p));
  });
  return null;
}
