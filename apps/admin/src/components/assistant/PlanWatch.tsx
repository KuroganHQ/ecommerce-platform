import { showToast } from "@platform/ui";
import { useQueryClient } from "@tanstack/solid-query";
import { createEffect, For, untrack } from "solid-js";
import { errorMessage, t } from "../../i18n/index.ts";
import { type BulkPlan, dropCachedRecords, useBulkPlan } from "../../lib/ai.ts";
import { ApiError } from "../../lib/api.ts";
import { openForm, planEnded, runningPlans, unwatchPlan } from "../../lib/assistant.ts";
import { planError } from "../../lib/plan.ts";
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
      description: p.progress.refusal ? errorMessage(planError(p.progress.refusal)) : undefined,
      tone: failed ? "error" : "success",
      closeLabel: t("common.close"),
    });
    dropCachedRecords(qc, "product", openForm("product") ? "leave to form" : "refetch");
    planEnded(p.id);
  };
  createEffect(() => {
    if (plan.error instanceof ApiError && plan.error.status === 404) unwatchPlan(props.id);
  });
  createEffect(() => {
    const p = plan.data;
    if (p?.status === "applied" || p?.status === "failed") untrack(() => ended(p));
  });
  return null;
}
