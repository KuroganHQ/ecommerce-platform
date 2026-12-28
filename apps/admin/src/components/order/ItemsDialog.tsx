import { Alert, Button, Dialog, showToast, TextField } from "@platform/ui";
import { createQuery, keepPreviousData, useQueryClient } from "@tanstack/solid-query";
import {
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  For,
  Match,
  onCleanup,
  Show,
  Switch,
} from "solid-js";
import { createStore } from "solid-js/store";
import { errorMessage, plural, t } from "../../i18n/index.ts";
import { ApiError, api, type Schemas, submission, tenantHeader, unwrap } from "../../lib/api.ts";
import { tenantKey, useMembership } from "../../lib/me.ts";
import { validQuantity } from "../../lib/new-order.ts";
import {
  byProduct,
  type ItemsDraft,
  itemChanges,
  itemRefusalOf,
  noAnswer,
  type Refusal,
  refusalOf,
  someChange,
  validKept,
} from "../../lib/order-items.ts";
import { nameOf, refusalKey } from "../../lib/orders.ts";
import { ItemRow } from "./ItemRow.tsx";
import { ItemSearch } from "./OrderSearch.tsx";
import { useFulfillmentRefresh, viewMoney } from "./shared.tsx";

type Data = { data: Schemas["AdminOrder"] };
type Changed = Schemas["ChangedItem"];

export const refusalText = (error: unknown, carrier: Schemas["Carrier"]) => {
  const code = refusalOf(error);
  return code ? t(refusalKey(code, carrier)) : errorMessage(error);
};

const askPreview = (id: string, body: Schemas["ItemChanges"]) =>
  unwrap(
    api.POST("/admin/v1/orders/{id}/edits/preview", {
      params: { header: tenantHeader(), path: { id } },
      body,
    }),
  );

async function mayChange(id: string): Promise<"yes" | Refusal> {
  try {
    await askPreview(id, {});
  } catch (error) {
    if (error instanceof ApiError && error.code === "nothing_to_change") return "yes";
    const code = refusalOf(error);
    if (code) return code;
    throw error;
  }
  throw new Error("an empty change got a price");
}

export function ChangeItems(props: Data) {
  const [open, setOpen] = createSignal(false);
  const [reloading, setReloading] = createSignal(false);
  let opener: HTMLButtonElement | undefined;
  const close = async (reload?: Promise<unknown>) => {
    setReloading(reload !== undefined);
    setOpen(false);
    await reload;
    setReloading(false);
    setTimeout(() => opener?.focus());
  };
  const waits = () => {
    setOpen(false);
    setTimeout(() => document.getElementById("main")?.focus());
  };
  const may = createQuery(() => ({
    queryKey: tenantKey(
      "order",
      props.data.order.id,
      "may-change-items",
      props.data.order.payment.change?.id,
    ),
    queryFn: () => mayChange(props.data.order.id),
    gcTime: 0,
    refetchOnWindowFocus: "always",
    refetchInterval: (q) => (q.state.data === "invoice_pending" ? 5_000 : false),
  }));
  const reason = () => (may.data === "yes" ? undefined : may.data);
  return (
    <>
      <Switch>
        <Match when={may.isError}>
          <p class="text-sm text-muted-foreground">{t("orderItems.unknown")}</p>
          <Button size="small" loading={may.isFetching} onClick={() => void may.refetch()}>
            {t("common.retry")}
          </Button>
        </Match>
        <Match when={may.data === "yes"}>
          <Button ref={opener} size="small" loading={reloading()} onClick={() => setOpen(true)}>
            {t("orderItems.title")}
          </Button>
        </Match>
        <Match when={reason()}>
          {(code) => (
            <p class="text-sm text-muted-foreground">
              {t("orderItems.locked", {
                reason: t(refusalKey(code(), props.data.order.shipping.carrier)),
              })}
            </p>
          )}
        </Match>
      </Switch>
      <Show when={open()}>
        <ItemsDialog data={props.data} onClose={close} onWaits={waits} />
      </Show>
    </>
  );
}

function ItemsDialog(
  props: Data & { onClose: (reload?: Promise<unknown>) => void; onWaits: () => void },
) {
  const qc = useQueryClient();
  const refresh = useFulfillmentRefresh();
  const { can } = useMembership();
  const id = props.data.order.id;
  const [draft, setDraft] = createStore<ItemsDraft>({ typed: {}, added: [] });
  const [iban, setIban] = createSignal("");
  const [ibanError, setIbanError] = createSignal("");
  const [notice, setNotice] = createSignal<{ tone: "warning" | "error"; text: string }>();
  const [sending, setSending] = createSignal(false);
  const [unanswered, setUnanswered] = createSignal<Schemas["OrderEditInput"]>();
  const submit = submission();
  const heading = createUniqueId();
  let alive = true;
  onCleanup(() => {
    alive = false;
  });
  let itemList: HTMLDivElement | undefined;
  let alertBox: HTMLDivElement | undefined;
  let ibanInput: HTMLInputElement | undefined;

  const lines = createMemo<Schemas["OrderLineView"][]>((before) =>
    before && unanswered() ? before : props.data.order.lines,
  );
  const line = (lineId: string) => lines().find((l) => l.id === lineId);
  const image = (lineId: string) =>
    props.data.line_products.find((p) => p.order_line_id === lineId)?.image;
  const asked = createMemo(() => itemChanges(lines(), draft), undefined, {
    equals: (a, b) => JSON.stringify(a) === JSON.stringify(b),
  });
  const previewKey = () => tenantKey("order-items", id, asked());
  const preview = createQuery(() => ({
    queryKey: previewKey(),
    queryFn: () => askPreview(id, asked() ?? {}),
    enabled: someChange(asked()) && !unanswered(),
    placeholderData: keepPreviousData,
    staleTime: 0,
    gcTime: 0,
  }));
  const shown = () => (someChange(asked()) && !preview.isError ? preview.data : undefined);
  const settled = () => preview.isSuccess && !preview.isPlaceholderData && !preview.isFetching;
  const forAdmin = () => shown()?.refund != null && !can("admin");
  createEffect(() => {
    const code = refusalOf(preview.error);
    if (code === "order_changed" || code === "nothing_to_change") void refresh();
  });

  const refused = createQuery(() => ({
    queryKey: tenantKey("order-items-refused", id, asked()),
    queryFn: async () => {
      const found = await Promise.all(
        byProduct(lines(), asked()).map((one) =>
          askPreview(id, one.changes).then(
            () => [],
            (error: unknown) => {
              const code = itemRefusalOf(error);
              return code ? [{ rows: one.rows, code }] : [];
            },
          ),
        ),
      );
      return found.flat();
    },
    enabled: itemRefusalOf(preview.error) !== undefined,
    staleTime: 0,
    gcTime: 0,
  }));
  const itemError = (item: string) => {
    const found =
      itemRefusalOf(preview.error) && refused.data?.find((refusal) => refusal.rows.includes(item));
    return found ? t(`orderItems.refused.${found.code}`) : undefined;
  };

  const edit = (change: () => void) => {
    setNotice(undefined);
    change();
  };
  const stop = (tone: "warning" | "error", text: string) => {
    setNotice({ tone, text });
    queueMicrotask(() => alertBox?.focus());
  };
  const stopAtIban = (text: string) => {
    setIbanError(text);
    queueMicrotask(() => ibanInput?.focus());
  };
  const close = () => {
    if (sending()) return;
    props.onClose(unanswered() && refresh());
  };

  const send = async () => {
    if (sending()) return;
    let body = unanswered();
    if (!body) {
      const changes = asked();
      const now = shown();
      if (!changes || !now || !settled() || forAdmin()) return;
      const account = iban().replace(/\s/g, "").toUpperCase();
      if (now.needs_iban && !account) return stopAtIban(t("orderItems.refused.iban_required"));
      body = {
        changes,
        confirmation: now.confirmation,
        iban: now.needs_iban ? account : null,
      };
    }
    setSending(true);
    setNotice(undefined);
    try {
      const answer = await api.POST("/admin/v1/orders/{id}/edits", {
        params: { header: submit.header(body), path: { id } },
        body,
      });
      const fresh = answer.error && "preview" in answer.error ? answer.error.preview : undefined;
      if (fresh && alive) {
        setUnanswered(undefined);
        qc.setQueryData(previewKey(), fresh);
        void refresh();
        return stop("warning", t("orderItems.refused.order_changed"));
      }
      const made = await unwrap(Promise.resolve(answer));
      submit.done();
      void refresh();
      if (!alive) return;
      if (made.due) props.onWaits();
      else props.onClose();
      showToast({
        title: t(made.due ? "orderItems.started" : "orderItems.done"),
        closeLabel: t("common.close"),
      });
    } catch (error) {
      if (!alive) return;
      if (noAnswer(error) || (unanswered() && !refusalOf(error))) {
        setUnanswered(body);
        return stop("error", t("orderItems.unanswered"));
      }
      setUnanswered(undefined);
      const code = refusalOf(error);
      if (code === "iban_required" || code === "invalid_iban")
        return stopAtIban(refusalText(error, props.data.order.shipping.carrier));
      const stale = code === "order_changed" || code === "nothing_to_change";
      stop(stale ? "warning" : "error", refusalText(error, props.data.order.shipping.carrier));
      void refresh();
      void preview.refetch();
    } finally {
      setSending(false);
    }
  };

  const problem = () =>
    notice() ??
    (someChange(asked()) && preview.isError
      ? {
          tone: "error" as const,
          text: refusalText(preview.error, props.data.order.shipping.carrier),
        }
      : undefined);
  const movedRow = (sign: string) => (item: Changed) => (
    <>
      <dt class="wrap-anywhere">{`${sign} ${item.quantity} × ${nameOf(item)}`}</dt>
      <dd>{viewMoney(item.total)}</dd>
    </>
  );

  return (
    <Dialog
      open
      onOpenChange={(open) => !open && close()}
      title={t("orderItems.title")}
      footer={
        <>
          <Button aria-disabled={sending()} onClick={close}>
            {t(unanswered() ? "common.close" : "common.cancel")}
          </Button>
          <Button
            variant="confirm"
            aria-busy={sending()}
            aria-disabled={sending() || (!unanswered() && (!shown() || !settled() || forAdmin()))}
            onClick={() => void send()}
          >
            {t(
              sending()
                ? "orderItems.sending"
                : unanswered()
                  ? "common.retry"
                  : "orderItems.confirm",
            )}
          </Button>
        </>
      }
    >
      <fieldset
        disabled={sending() || unanswered() !== undefined}
        class="flex min-w-0 flex-col gap-4"
        aria-label={t("orders.items")}
      >
        <ul class="divide-y divide-border">
          <For each={lines().map((l) => l.id)}>
            {(lineId) => {
              const name = () => nameOf(line(lineId) ?? { name: "", options_label: "" });
              const now = () => String(line(lineId)?.quantity ?? 0);
              const typed = () => draft.typed[lineId] ?? now();
              const gone = () => typed().trim() === "0";
              const type = (value: string) =>
                edit(() => setDraft("typed", lineId, value.trim() === now() ? undefined : value));
              return (
                <ItemRow
                  name={name()}
                  sku={line(lineId)?.sku ?? ""}
                  image={image(lineId)}
                  price={line(lineId)?.unit_price}
                  quantity={typed()}
                  onQuantity={type}
                  hint={
                    gone()
                      ? t("orderItems.removed")
                      : typed().trim() === now()
                        ? undefined
                        : t("orderItems.before", { count: now() })
                  }
                  error={validKept(typed()) ? itemError(lineId) : t("orderItems.quantityInvalid")}
                  back={gone()}
                  action={t(gone() ? "orderItems.putBack" : "newOrder.removeItem", {
                    name: name(),
                  })}
                  onAction={() => type(gone() ? now() : "0")}
                />
              );
            }}
          </For>
          <For each={draft.added}>
            {(added, i) => {
              const name = () => [added.name, added.variant].filter(Boolean).join(", ");
              return (
                <ItemRow
                  name={name()}
                  sku={added.sku}
                  image={added.image}
                  quantity={added.quantity}
                  onQuantity={(value) => edit(() => setDraft("added", i(), "quantity", value))}
                  hint={t("orderItems.new")}
                  error={
                    validQuantity(added.quantity)
                      ? itemError(added.variant_id)
                      : t("newOrder.quantityInvalid")
                  }
                  action={t("newOrder.removeItem", { name: name() })}
                  onAction={() => {
                    edit(() =>
                      setDraft("added", (all) =>
                        all.filter((l) => l.variant_id !== added.variant_id),
                      ),
                    );
                    itemList?.querySelector("input")?.focus();
                  }}
                />
              );
            }}
          </For>
        </ul>
        <div ref={itemList}>
          <ItemSearch
            onPick={(picked) =>
              edit(() => {
                const at = draft.added.findIndex((l) => l.variant_id === picked.variant_id);
                if (at < 0) setDraft("added", draft.added.length, { ...picked, quantity: "1" });
                else setDraft("added", at, "quantity", (q) => String((Number(q) || 0) + 1));
              })
            }
          />
        </div>
        <Show when={shown()?.needs_iban}>
          <TextField
            label={t("fulfillment.iban")}
            description={t("orderItems.ibanHint")}
            error={ibanError()}
            required
            value={iban()}
            onChange={(value) => {
              setIbanError("");
              edit(() => setIban(value));
            }}
            maxLength={42}
            ref={(el) => {
              ibanInput = el;
            }}
          />
        </Show>
      </fieldset>

      <section
        aria-labelledby={heading}
        class="flex flex-col gap-3 rounded-md border border-border bg-subtle p-3 text-sm"
      >
        <h3 id={heading} class="font-semibold text-heading">
          {t("orderItems.result")}
        </h3>
        <div aria-live="polite" aria-busy={shown() !== undefined && !settled()}>
          <Show
            when={shown()}
            fallback={
              <Show when={!problem()}>
                <p>
                  {t(
                    !asked()
                      ? "orderItems.checkQuantities"
                      : someChange(asked())
                        ? "common.loading"
                        : "orderItems.nothing",
                  )}
                </p>
              </Show>
            }
          >
            {(now) => (
              <dl
                class="grid grid-cols-[minmax(0,1fr)_auto] gap-y-1.5 [&_dd]:figures [&_dd]:pl-4 [&_dd]:text-right"
                classList={{ "opacity-60": !settled() && !unanswered() }}
              >
                <For each={now().removed}>{movedRow("−")}</For>
                <For each={now().added}>{movedRow("+")}</For>
                <dt class="border-t border-border pt-1.5">{t("orderItems.oldTotal")}</dt>
                <dd class="border-t border-border pt-1.5">{viewMoney(now().old_total)}</dd>
                <dt class="font-semibold text-heading">{t("orderItems.newTotal")}</dt>
                <dd class="font-semibold text-heading">{viewMoney(now().new_total)}</dd>
                <dt>{t("orderItems.difference")}</dt>
                <dd>{viewMoney(now().difference)}</dd>
                <Show
                  when={now().due}
                  fallback={
                    <>
                      <dt>
                        {now().refund
                          ? t(now().needs_iban ? "orderItems.backByBank" : "orderItems.backToCard")
                          : t("orderItems.goesBack")}
                      </dt>
                      <dd>
                        <Show when={now().refund} fallback={t("orderItems.none")}>
                          {(back) => <>{viewMoney(back())}</>}
                        </Show>
                      </dd>
                    </>
                  }
                >
                  {(due) => (
                    <>
                      <dt class="font-semibold text-heading">{t("orderItems.due")}</dt>
                      <dd class="font-semibold text-heading">{viewMoney(due())}</dd>
                    </>
                  )}
                </Show>
                <Show
                  when={now().documents.length}
                  fallback={
                    <>
                      <dt>{t("orderItems.documents")}</dt>
                      <dd>{t("orderItems.none")}</dd>
                    </>
                  }
                >
                  <For each={now().documents}>
                    {(document) => (
                      <>
                        <dt>
                          {document.kind === "credit_note"
                            ? t("orderItems.creditNote", { number: document.corrects ?? "" })
                            : t("orderItems.invoice")}
                        </dt>
                        <dd>{viewMoney(document.total)}</dd>
                      </>
                    )}
                  </For>
                </Show>
              </dl>
            )}
          </Show>
        </div>
        <Show when={shown()}>
          {(now) => (
            <p class="text-muted-foreground">
              <Show when={now().due} fallback={t("orderItems.email")}>
                {plural("orderItems.daysToPay", now().days_to_pay ?? 0)} {t("orderItems.stays")}
              </Show>
            </p>
          )}
        </Show>
        <Show when={forAdmin()}>
          <Alert tone="warning" live>
            {t("orderItems.forAdmin")}
          </Alert>
        </Show>
        <div ref={alertBox} tabindex="-1" class="outline-none empty:hidden">
          <Show when={problem()}>
            {(now) => (
              <Alert
                tone={now().tone}
                live
                actions={
                  !notice() && noAnswer(preview.error) ? (
                    <Button onClick={() => void preview.refetch()}>{t("common.retry")}</Button>
                  ) : undefined
                }
              >
                {now().text}
              </Alert>
            )}
          </Show>
        </div>
      </section>
    </Dialog>
  );
}
