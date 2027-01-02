import {
  Alert,
  Button,
  ConfirmDialog,
  ProgressBar,
  Spinner,
  Th,
  tableClass,
  tdClass,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Match, Show, Switch } from "solid-js";
import { errorMessage, t } from "../../i18n/index.ts";
import { minorToMajor, type Operation, useBulkPlan } from "../../lib/ai.ts";
import { api, type Schemas, submission, tenantHeader, unwrap } from "../../lib/api.ts";
import { watchPlan } from "../../lib/assistant.ts";
import { tenantKey } from "../../lib/me.ts";
import { planError } from "../../lib/plan.ts";
import { ErrorText } from "../Plan.tsx";
import { announceOutcome, ChangeCard, Failure, planFailure, planResult } from "./parts.tsx";

function describe(op: Operation): string {
  switch (op.op) {
    case "set_field":
      return t("ai.op_set_field", {
        field: t(`ai.field_${op.field}`),
        locale: op.locale ? ` (${op.locale.toUpperCase()})` : "",
        value: op.value,
      });
    case "adjust_price":
      return op.percent !== null && op.percent !== undefined
        ? t("ai.op_adjust_percent", {
            market: op.market.toUpperCase(),
            percent: `${op.percent > 0 ? "+" : ""}${op.percent}`,
          })
        : t("ai.op_adjust_amount", {
            market: op.market.toUpperCase(),
            amount: minorToMajor(op.amount_minor ?? 0),
          });
    case "add_category":
      return t("ai.op_add_category", { category: op.category });
    case "remove_category":
      return t("ai.op_remove_category", { category: op.category });
    case "set_parameter":
      return t("ai.op_set_parameter", { parameter: op.parameter, value: op.value });
    case "set_status":
      return t("ai.op_set_status", { status: t(`status.${op.status}`) });
  }
}

const amount = (value: string) => value.replace(/ (?=[A-Z]{3}$)/, "\u00a0");

function selection(s: Schemas["Selector"]): string[] {
  const out: string[] = [];
  if (s.categories?.length) out.push(t("ai.sel_categories", { list: s.categories.join(", ") }));
  if (s.brands?.length) out.push(t("ai.sel_brands", { list: s.brands.join(", ") }));
  if (s.statuses?.length)
    out.push(t("ai.sel_statuses", { list: s.statuses.map((x) => t(`status.${x}`)).join(", ") }));
  for (const p of s.parameters ?? [])
    out.push(t("ai.sel_parameter", { parameter: p.parameter, value: p.value }));
  if (s.price)
    out.push(
      t("ai.sel_price", {
        market: s.price.market.toUpperCase(),
        min: s.price.min_minor != null ? minorToMajor(s.price.min_minor) : "–",
        max: s.price.max_minor != null ? minorToMajor(s.price.max_minor) : "–",
      }),
    );
  return out.length ? out : [t("ai.sel_all")];
}

export function PlanCard(props: { id: string; awaited: boolean; onAgain?: () => void }) {
  const qc = useQueryClient();
  const [error, setError] = createSignal<unknown>();
  const [confirming, setConfirming] = createSignal(false);
  const plan = useBulkPlan(() => props.id);
  const applying = submission();

  const apply = createMutation(() => ({
    mutationFn: () => {
      const id = props.id;
      return unwrap(
        api.POST("/admin/v1/ai/bulk-plans/{id}/apply", {
          params: { header: applying.header({ apply: id }), path: { id } },
        }),
      );
    },
    onMutate: () => setError(undefined),
    onSuccess: (p) => {
      applying.done();
      setConfirming(false);
      qc.setQueryData(tenantKey("ai-plan", p.id), p);
      watchPlan(p.id);
      void plan.refetch();
    },
    onError: (e: unknown) => {
      setConfirming(false);
      setError(e);
      void plan.refetch();
    },
  }));

  const discard = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/ai/bulk-plans/{id}/discard", {
          params: { header: tenantHeader(), path: { id: props.id } },
        }),
      ),
    onMutate: () => setError(undefined),
    onSuccess: (p) => qc.setQueryData(tenantKey("ai-plan", p.id), p),
    onError: (e: unknown) => {
      setError(e);
      void plan.refetch();
    },
  }));

  const status = () => {
    const s = plan.data?.status ?? "pending";
    return s === "rejected" ? "failed" : s;
  };
  const handled = () => (plan.data?.progress.done ?? 0) + (plan.data?.progress.skipped ?? 0);

  announceOutcome(
    () => plan.data?.status,
    () => (plan.data?.errors ?? []).map(planFailure).join(" "),
    props.awaited,
  );
  createEffect(() => {
    if (status() === "applying") watchPlan(props.id);
  });

  return (
    <ChangeCard id={props.id} status={status()} title={t("ai.explanation")}>
      <div class="flex flex-col gap-4">
        <Show when={plan.isError}>
          <Alert
            tone="error"
            actions={<Button onClick={() => void plan.refetch()}>{t("common.retry")}</Button>}
          >
            {errorMessage(plan.error)}
          </Alert>
        </Show>
        <Show when={plan.data?.plan}>
          {(pl) => (
            <div class="flex flex-col gap-1 text-sm">
              <p>{pl().explanation}</p>
              <h3 class="mt-2 font-semibold text-heading">{t("ai.operations")}</h3>
              <ul class="ml-4 list-disc">
                <For each={pl().operations}>{(op) => <li>{describe(op)}</li>}</For>
              </ul>
              <h3 class="mt-2 font-semibold text-heading">{t("ai.selection")}</h3>
              <ul class="ml-4 list-disc">
                <For each={selection(pl().selector)}>{(s) => <li>{s}</li>}</For>
              </ul>
            </div>
          )}
        </Show>
        <Switch>
          <Match when={!plan.isError && status() === "pending"}>
            <p class="flex items-center gap-2 text-sm text-muted-foreground">
              <Spinner size="sm" />
              {t("ai.planning")}
            </p>
          </Match>
          <Match when={status() === "failed"}>
            <For each={plan.data?.errors}>
              {(e) => (
                <Failure
                  code={e}
                  wrap={(r) => `${t("ai.rejected")}. ${r}`}
                  onAgain={props.onAgain}
                />
              )}
            </For>
          </Match>
          <Match when={plan.data?.status === "ready" && plan.data}>
            {(p) => (
              <>
                <p class="text-sm text-muted-foreground">{t("ai.planHint")}</p>
                <p class="text-sm font-semibold text-heading">
                  {t("ai.matching", { count: p().target_count })}
                </p>
                <div class="max-h-80 overflow-auto rounded-md border border-border">
                  <table class={tableClass} aria-label={t("ai.preview")}>
                    <caption class="border-b border-border bg-subtle px-3 py-2 text-left text-sm font-semibold text-heading">
                      {t("ai.preview")}
                    </caption>
                    <thead>
                      <tr>
                        <Th>{t("ai.product")}</Th>
                        <Th>{t("ai.before")}</Th>
                        <Th>{t("ai.after")}</Th>
                      </tr>
                    </thead>
                    <tbody>
                      <For each={p().sample}>
                        {(row) => (
                          <For each={row.changes}>
                            {(c, i) => (
                              <tr>
                                <td class={tdClass}>
                                  <Show when={i() === 0}>
                                    <A
                                      href={`/products/${row.product_id}`}
                                      class="font-semibold text-heading hover:text-accent-700 hover:underline"
                                    >
                                      {row.name}
                                    </A>
                                  </Show>
                                  <span class="block text-xs text-muted-foreground">{c.what}</span>
                                </td>
                                <td class={`${tdClass} figures text-muted-foreground`}>
                                  {amount(c.before) || "–"}
                                </td>
                                <td class={`${tdClass} figures font-semibold text-heading`}>
                                  {amount(c.after)}
                                </td>
                              </tr>
                            )}
                          </For>
                        )}
                      </For>
                    </tbody>
                  </table>
                </div>
                <Show when={p().needs_fresh_auth}>
                  <p class="text-sm text-muted-foreground">{t("ai.freshAuthHint")}</p>
                </Show>
                <Show when={error()}>
                  <Alert tone="error">{errorMessage(error())}</Alert>
                </Show>
                <div class="flex flex-wrap gap-2">
                  <Button variant="confirm" onClick={() => setConfirming(true)}>
                    {t("ai.apply", { count: p().target_count })}
                  </Button>
                  <Button loading={discard.isPending} onClick={() => discard.mutate()}>
                    {t("ai.discard")}
                  </Button>
                </div>
              </>
            )}
          </Match>
          <Match when={status() === "discarded"}>
            <p class="text-sm">{t("ai.discarded")}</p>
          </Match>
          <Match when={status() === "applying"}>
            <div class="flex flex-col gap-2">
              <p class="text-sm">
                {t("ai.applying", {
                  done: handled(),
                  total: plan.data?.progress.total ?? plan.data?.target_count ?? 0,
                })}
              </p>
              <ProgressBar
                tone="info"
                label={t("ai.progress")}
                max={plan.data?.progress.total || 1}
                value={handled()}
              />
            </div>
          </Match>
          <Match when={status() === "applied"}>
            <Show when={plan.data}>
              {(p) => (
                <>
                  <Alert tone="success">{planResult(p())}</Alert>
                  <Show when={p().progress.refusal}>
                    {(refusal) => (
                      <Alert tone="warning">
                        <ErrorText error={planError(refusal())} />
                      </Alert>
                    )}
                  </Show>
                </>
              )}
            </Show>
          </Match>
        </Switch>
      </div>
      <ConfirmDialog
        open={confirming()}
        onOpenChange={setConfirming}
        title={t("ai.confirmTitle", { count: plan.data?.target_count ?? 0 })}
        description={t("ai.confirmDesc")}
        confirmLabel={t("ai.apply", { count: plan.data?.target_count ?? 0 })}
        cancelLabel={t("common.cancel")}
        pending={apply.isPending}
        onConfirm={() => apply.mutate()}
      />
    </ChangeCard>
  );
}
