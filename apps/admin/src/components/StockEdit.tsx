import { Alert, Button, showToast, TextField, tdClass } from "@platform/ui";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, Show } from "solid-js";
import { createStore } from "solid-js/store";
import { errorMessage, t } from "../i18n/index.ts";
import { api, type Schemas, submission, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { stockChange } from "../lib/stock.ts";

export type StockLevel = Schemas["Level"];
/** Stock numbers typed but not saved, by variant. */
export type TypedStock = Record<string, { count: string; note: string } | undefined>;

/** Stock changes typed in table rows; keep it outside `QueryState`, which builds rows again. */
export function createStockEdit(initial: TypedStock = {}, onSaved?: () => void) {
  const qc = useQueryClient();
  const [typed, setTyped] = createStore<TypedStock>({ ...initial });
  const [error, setError] = createSignal<{ variant: string; message: string }>();
  // Pressing Save again after a lost response reuses the Idempotency-Key (no double +10).
  const adjustment = submission();
  const save = createMutation(() => ({
    mutationFn: (level: StockLevel) => {
      const entry = typed[level.variant_id];
      const change = stockChange(entry?.count ?? "", level.on_hand);
      if (!change || change.after < 0) throw new Error("invalid_quantity");
      const body = { ...change.body, note: entry?.note.trim() || null };
      return unwrap(
        api.POST("/admin/v1/inventory/{variant_id}/adjustments", {
          params: {
            header: adjustment.header({ variant: level.variant_id, ...body }),
            path: { variant_id: level.variant_id },
          },
          body,
        }),
      );
    },
    onSuccess: async (_, level) => {
      adjustment.done();
      setTyped(level.variant_id, undefined);
      setError(undefined);
      onSaved?.();
      void qc.invalidateQueries({ queryKey: tenantKey("movements", level.variant_id) });
      void qc.invalidateQueries({ queryKey: tenantKey("products") });
      await qc.invalidateQueries({ queryKey: tenantKey("inventory") });
      document.querySelector<HTMLElement>(`[data-stock="${level.variant_id}"]`)?.focus();
      showToast({ title: t("inventory.adjusted"), closeLabel: t("common.close") });
    },
    onError: (err, level) =>
      setError({
        variant: level.variant_id,
        message:
          err instanceof Error && err.message === "invalid_quantity"
            ? t("errors.invalid_quantity")
            : errorMessage(err),
      }),
  }));
  return {
    typed,
    save,
    error: (variant: string) => (error()?.variant === variant ? error()?.message : undefined),
    set: (level: StockLevel, patch: Partial<{ count: string; note: string }>) => {
      const next = {
        ...(typed[level.variant_id] ?? { count: String(level.on_hand), note: "" }),
        ...patch,
      };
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

/** Enter saves the change and Escape drops it (the row may sit inside another form). */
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
    <Show
      when={props.level.track}
      fallback={<span class="text-sm text-muted-foreground">{t("inventory.untracked")}</span>}
    >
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
    </Show>
  );
}

/** Under a row whose stock number was changed: what it becomes, why, and Save. */
export function StockChangeRow(props: {
  stock: StockEdit;
  level: StockLevel;
  name: string;
  columns: number;
}) {
  const entry = () => props.stock.typed[props.level.variant_id];
  const change = () => stockChange(entry()?.count ?? "", props.level.on_hand);
  return (
    <Show when={entry()}>
      {(typed) => (
        <tr class="bg-subtle">
          <td colspan={props.columns} class={tdClass}>
            <div class="flex flex-wrap items-end gap-2">
              <p class="figures basis-full text-sm" aria-live="polite">
                <Show when={change()} fallback={t("inventory.typeHint")}>
                  {(c) => (
                    <strong class="font-semibold text-heading">
                      {props.level.on_hand} → {c().after}
                    </strong>
                  )}
                </Show>
              </p>
              <TextField
                class="min-w-40 flex-1"
                label={t("inventory.note")}
                placeholder={t("inventory.noteHint")}
                value={typed().note}
                onChange={(note) => props.stock.set(props.level, { note })}
                maxLength={500}
                ref={(input) => shortcuts(input, props.stock, () => props.level)}
              />
              <Button
                variant="confirm"
                loading={props.stock.save.isPending}
                onClick={() => props.stock.save.mutate(props.level)}
              >
                {t("inventory.saveStock")}
                <span class="sr-only">: {props.name}</span>
              </Button>
              <Button onClick={() => props.stock.cancel(props.level)}>{t("common.cancel")}</Button>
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
