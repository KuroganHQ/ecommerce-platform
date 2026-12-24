import { Alert, Button, Icon, SelectField, showToast, TextField, tdClass } from "@platform/ui";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, Show } from "solid-js";
import { createStore } from "solid-js/store";
import { errorMessage, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { STOCK_REASONS, type StockReason, stockChange, usualReason } from "../lib/stock.ts";

export const stackedCell = "px-3 py-2 align-middle @lg:table-cell @lg:h-row";

export type StockLevel = Schemas["LevelRow"];
interface TypedChange {
  count: string;
  reason?: StockReason;
  other?: string;
}
export type TypedStock = Record<string, TypedChange | undefined>;

const reasonOf = (typed: TypedChange) => typed.reason ?? usualReason(typed.count);

async function levelNow(level: StockLevel): Promise<StockLevel | undefined> {
  const page = await unwrap(
    api.GET("/admin/v1/inventory", {
      params: {
        header: tenantHeader(),
        query: { product_id: level.product_id, q: level.sku, limit: 100 },
      },
    }),
  );
  return page.items.find((l) => l.variant_id === level.variant_id);
}

export function createStockEdit(initial: TypedStock = {}, onSaved?: () => void) {
  const qc = useQueryClient();
  const [typed, setTyped] = createStore<TypedStock>({ ...initial });
  const [error, setError] = createSignal<{ variant: string; message: string }>();
  const [saved, setSaved] = createSignal<ReadonlySet<string>>(new Set());
  const adjustment = submission();
  const save = createMutation(() => ({
    mutationFn: async (level: StockLevel) => {
      const entry = typed[level.variant_id];
      const sent = JSON.stringify(entry);
      const change = stockChange(entry?.count ?? "", level.on_hand);
      if (!entry || !change) throw new Error("invalid_quantity");
      const reason = reasonOf(entry);
      const note = reason === "other" ? entry.other?.trim() : t(`inventory.reason_${reason}`);
      if (!note) throw new Error("reason_missing");
      const body = { ...change.body, note };
      await unwrap(
        api.POST("/admin/v1/inventory/{variant_id}/adjustments", {
          params: {
            header: adjustment.header({ variant: level.variant_id, ...body }),
            path: { variant_id: level.variant_id },
          },
          body,
        }),
      );
      return sent;
    },
    onSuccess: async (sent, level) => {
      adjustment.done();
      const typedOn = JSON.stringify(typed[level.variant_id]) !== sent;
      if (!typedOn) setTyped(level.variant_id, undefined);
      setSaved(new Set([...saved(), level.variant_id]));
      setError(undefined);
      onSaved?.();
      void qc.invalidateQueries({ queryKey: tenantKey("movements", level.variant_id) });
      void qc.invalidateQueries({ queryKey: tenantKey("products") });
      await qc.invalidateQueries({ queryKey: tenantKey("inventory") });
      if (!typedOn)
        document.querySelector<HTMLElement>(`[data-stock="${level.variant_id}"]`)?.focus();
      showToast({ title: t("inventory.adjusted"), closeLabel: t("common.close") });
    },
    onError: async (err, level) => {
      const fail = (message: string) => setError({ variant: level.variant_id, message });
      if (err.message === "invalid_quantity") fail(t("errors.invalid_quantity"));
      else if (err.message === "reason_missing") fail(t("inventory.reasonMissing"));
      else fail(errorMessage(err));
      if (!(err instanceof ApiError && err.code === "below_reserved")) return;
      void qc.invalidateQueries({ queryKey: tenantKey("inventory") });
      const now = await levelNow(level).catch(() => undefined);
      if (now)
        fail(t("inventory.tooLow", { stock: String(now.on_hand), reserved: String(now.reserved) }));
    },
  }));
  return {
    typed,
    save,
    saved: (variant: string) => saved().has(variant),
    error: (variant: string) => (error()?.variant === variant ? error()?.message : undefined),
    set: (level: StockLevel, patch: Partial<TypedChange>) => {
      const next = { count: String(level.on_hand), ...typed[level.variant_id], ...patch };
      setTyped(level.variant_id, next.count === String(level.on_hand) ? undefined : next);
      setError(undefined);
    },
    cancel: (level: StockLevel) => {
      setTyped(level.variant_id, undefined);
      setError(undefined);
    },
  };
}

export type StockEdit = ReturnType<typeof createStockEdit>;

function shortcuts(input: HTMLInputElement, stock: StockEdit, level: () => StockLevel) {
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      if (stock.typed[level().variant_id] && !stock.save.isPending) stock.save.mutate(level());
    } else if (e.key === "Escape") stock.cancel(level());
  });
}

export function StockInput(props: { stock: StockEdit; level: StockLevel; name: string }) {
  return (
    <>
      <TextField
        class="ml-auto w-20"
        hideLabel
        label={`${t("inventory.onHand")}: ${props.name}`}
        value={props.stock.typed[props.level.variant_id]?.count ?? String(props.level.on_hand)}
        onChange={(count) => props.stock.set(props.level, { count })}
        inputClass="figures text-right"
        ref={(input) => {
          input.dataset.stock = props.level.variant_id;
          shortcuts(input, props.stock, () => props.level);
        }}
      />
      <Show when={!props.level.track}>
        <span class="block text-xs text-muted-foreground">{t("inventory.untracked")}</span>
      </Show>
    </>
  );
}

export function StockChangeRow(props: {
  stock: StockEdit;
  level: StockLevel;
  name: string;
  columns: number;
  stacked?: boolean;
}) {
  const row = () => `bg-subtle ${props.stacked ? "block @lg:table-row" : ""}`;
  const cell = () => `${props.stacked ? `${stackedCell} block` : tdClass} text-left`;
  const entry = () => props.stock.typed[props.level.variant_id];
  const change = () => stockChange(entry()?.count ?? "", props.level.on_hand);
  return (
    <Show
      when={entry()}
      fallback={
        <Show when={props.stock.saved(props.level.variant_id)}>
          <tr class={row()}>
            <td colspan={props.columns} class={cell()}>
              <p class="figures flex items-center gap-2 text-sm">
                <Icon name="check-circle" class="shrink-0 text-success-600" />
                {props.level.track
                  ? t("inventory.savedNow", {
                      stock: String(props.level.on_hand),
                      available: String(props.level.available),
                    })
                  : t("inventory.savedNowUntracked", { stock: String(props.level.on_hand) })}
              </p>
            </td>
          </tr>
        </Show>
      }
    >
      {(typed) => (
        <tr class={row()}>
          <td colspan={props.columns} class={cell()}>
            <div class="flex flex-wrap items-end gap-2">
              <p class="figures basis-full text-sm text-muted-foreground" aria-live="polite">
                <Show when={change()} fallback={t("inventory.typeHint")}>
                  {(c) => (
                    <strong class="font-semibold text-heading">
                      {props.level.track
                        ? t("inventory.afterSaving", {
                            stock: String(c().after),
                            available: String(c().after - props.level.reserved),
                          })
                        : t("inventory.afterSavingUntracked", { stock: String(c().after) })}
                    </strong>
                  )}
                </Show>
              </p>
              <SelectField
                class="min-w-32 flex-1"
                label={t("inventory.note")}
                value={reasonOf(typed())}
                options={STOCK_REASONS.map((r) => ({
                  value: r,
                  label: t(`inventory.reason_${r}`),
                }))}
                onChange={(reason) =>
                  props.stock.set(props.level, { reason: reason as StockReason })
                }
              />
              <Show when={reasonOf(typed()) === "other"}>
                <TextField
                  class="min-w-32 flex-1"
                  label={t("inventory.reasonText")}
                  value={typed().other ?? ""}
                  onChange={(other) => props.stock.set(props.level, { other })}
                  maxLength={500}
                  ref={(input) => shortcuts(input, props.stock, () => props.level)}
                />
              </Show>
              <Button
                variant="confirm"
                loading={props.stock.save.isPending}
                onClick={() => props.stock.save.mutate(props.level)}
              >
                {t("inventory.saveStock")}
                <span class="sr-only">: {props.name}</span>
              </Button>
              <Button onClick={() => props.stock.cancel(props.level)}>{t("common.cancel")}</Button>
              <p class="basis-full text-sm text-muted-foreground">{t("inventory.atOnce")}</p>
              <Show when={props.stock.error(props.level.variant_id)}>
                {(message) => (
                  <Alert tone="error" class="basis-full">
                    {message()}
                  </Alert>
                )}
              </Show>
            </div>
          </td>
        </tr>
      )}
    </Show>
  );
}
