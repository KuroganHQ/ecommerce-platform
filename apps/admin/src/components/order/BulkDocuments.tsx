import { Alert, Button } from "@platform/ui";
import { createSignal, For, onCleanup, Show } from "solid-js";
import { locale, t } from "../../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { requestDocument } from "../../lib/documents.ts";
import { DocumentError, pollDocument } from "../../lib/fulfillment.ts";
import { inPerson } from "../../lib/orders.ts";
import { ApiProblem, problemText } from "../CheckoutSettings.tsx";
import { downloadTab, showDownload, useFulfillmentRefresh } from "./shared.tsx";

export function BulkDocuments(props: {
  orders: Pick<Schemas["AdminOrderSummary"], "id" | "number" | "carrier" | "fulfillment_status">[];
  onClear: () => void;
}) {
  const [pending, setPending] = createSignal(false);
  const [ready, setReady] = createSignal(false);
  const [error, setError] = createSignal<unknown>();
  const [failures, setFailures] = createSignal<{ number: string; error: ApiError }[]>([]);
  const refresh = useFulfillmentRefresh();
  let controller: AbortController | undefined;
  let tab: Window | undefined;
  onCleanup(() => {
    controller?.abort();
    if (pending()) tab?.close();
  });
  const run = async (kind: "labels" | "packing_slips") => {
    if (pending() || props.orders.length < 1 || props.orders.length > 100) return;
    const orders = [...props.orders];
    setPending(true);
    setReady(false);
    setError(undefined);
    setFailures([]);
    controller = new AbortController();
    const signal = controller.signal;
    const timer = setTimeout(
      () => controller?.abort(new DocumentError("document_timeout")),
      60_000,
    );
    try {
      tab = undefined;
      tab = downloadTab();
      const header = tenantHeader();
      const requested = await requestDocument(
        { kind, order_ids: orders.map((o) => o.id), locale: locale() },
        signal,
      );
      setFailures(
        requested.failures.map((f) => ({
          number: orders.find((o) => o.id === f.order_id)?.number ?? f.order_id,
          error: new ApiError(0, f.code, f.error, f.field ?? undefined),
        })),
      );
      const doc = await pollDocument(
        () =>
          unwrap(
            api.GET("/admin/v1/documents/{id}", {
              params: { header, path: { id: requested.id } },
              signal,
            }),
          ),
        signal,
      );
      signal.throwIfAborted();
      if (!doc.url) throw new DocumentError("document_failed");
      showDownload(tab, doc.url);
      setReady(true);
    } catch (error) {
      tab?.close();
      if (signal.reason instanceof DocumentError) setError(new ApiError(0, signal.reason.code));
      else if (!signal.aborted)
        setError(
          error instanceof DocumentError ? new ApiError(0, error.code, error.detail) : error,
        );
    } finally {
      clearTimeout(timer);
      setPending(false);
      void refresh();
    }
  };
  const close = () => {
    setReady(false);
    setError(undefined);
    setFailures([]);
    props.onClear();
  };
  const toPack = () =>
    props.orders.filter((o) => inPerson(o.carrier) && o.fulfillment_status === "unfulfilled");
  const shown = () =>
    props.orders.length > 0 || pending() || ready() || Boolean(error()) || failures().length > 0;
  return (
    <Show when={shown()}>
      <div class="sticky bottom-[calc(var(--bottom-bar)+0.75rem)] z-20 mt-4 grid gap-2 rounded-lg border border-border-strong bg-card p-3 shadow-overlay">
        <div class="flex flex-wrap items-center gap-2">
          <span class="figures mr-auto text-sm font-semibold text-heading">
            {t("fulfillment.selected", { count: props.orders.length })}
          </span>
          <Button
            icon="download"
            disabled={!props.orders.length || props.orders.length > 100}
            loading={pending()}
            onClick={() => void run("labels")}
          >
            {t("fulfillment.printLabels")}
          </Button>
          <Button
            icon="download"
            disabled={!props.orders.length || props.orders.length > 100}
            loading={pending()}
            onClick={() => void run("packing_slips")}
          >
            {t("fulfillment.packingSlips")}
          </Button>
          <Button category="tertiary" disabled={pending()} onClick={close}>
            {t("orders.clearSelection")}
          </Button>
        </div>
        <Show when={toPack().length}>
          <p class="text-sm text-muted-foreground">
            {t("handover.bulk", {
              numbers: toPack()
                .map((o) => o.number)
                .join(", "),
            })}
          </p>
        </Show>
        <div role="status" aria-live="polite" class="text-sm text-muted-foreground empty:hidden">
          <Show when={pending()}>{t("fulfillment.generating")}</Show>
          <Show when={ready()}>{t("fulfillment.documentReady")}</Show>
        </div>
        <ApiProblem error={error()} />
        <Show when={failures().length}>
          <Alert tone="error">
            <ul>
              <For each={failures()}>
                {(failure) => (
                  <li>
                    {failure.number}: {problemText(failure.error)}
                  </li>
                )}
              </For>
            </ul>
          </Alert>
        </Show>
      </div>
    </Show>
  );
}
