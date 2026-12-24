import { Badge, Button, type ButtonSize, Icon, type Tone } from "@platform/ui";
import { useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, Match, onCleanup, Show, Switch } from "solid-js";
import { locale, plural, t } from "../../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { mediaUrl } from "../../lib/config.ts";
import { safeDownloadUrl } from "../../lib/fulfillment.ts";
import { tenantKey } from "../../lib/me.ts";
import { formatMoney } from "../../lib/money.ts";
import { isErased, openReturn, problemState } from "../../lib/orders.ts";
import { ApiProblem } from "../CheckoutSettings.tsx";

export const customerName = (name: string | null | undefined, email: string) =>
  isErased(email) ? t("orders.removedCustomer") : (name ?? email);

export const adminMoney = (minor: number, currency: string) =>
  formatMoney(minor, currency, locale());

export const viewMoney = (money: Pick<Schemas["MoneyView"], "amount_minor" | "currency">) =>
  adminMoney(money.amount_minor, money.currency);

export const lateText = (days: number) =>
  days > 0 ? plural("withdrawals.daysLate", days) : t("fulfillment.overdue");

export function ReturnBadge(props: { order: Schemas["AdminOrderSummary"] }) {
  return (
    <Show when={openReturn(props.order)}>
      {(state) => {
        const now = state();
        return now.key === "late" ? (
          <Badge tone="error">{lateText(now.days)}</Badge>
        ) : (
          <Badge tone="warning">{t("withdrawals.openReturn")}</Badge>
        );
      }}
    </Show>
  );
}

export function ProblemBadge(props: { money: Schemas["ExceptionMoney"] }) {
  const state = () => problemState(props.money);
  return (
    <Switch
      fallback={
        <Badge tone="warning" icon="warning">
          {t("orders.toReturn", { amount: viewMoney(props.money.to_return) })}
        </Badge>
      }
    >
      <Match when={state() === "on_its_way"}>
        <Badge tone="info">{t("orders.onItsWay")}</Badge>
      </Match>
      <Match when={state() === "returned"}>
        <Badge>{t("orders.moneyReturned")}</Badge>
      </Match>
    </Switch>
  );
}

export function useHashTarget(ready: () => unknown) {
  let done = false;
  createEffect(() => {
    if (done || !ready()) return;
    done = true;
    document.getElementById(location.hash.slice(1))?.scrollIntoView({ block: "center" });
  });
}

export function Picture(props: { image?: string | null }) {
  const box = "size-10 shrink-0 rounded-md border border-border";
  return (
    <Show
      when={props.image}
      fallback={
        <span class={`${box} grid place-items-center bg-subtle text-faint-foreground`}>
          <Icon name="package" />
        </span>
      }
    >
      {(key) => (
        <img src={mediaUrl(key())} alt="" loading="lazy" class={`${box} bg-subtle object-cover`} />
      )}
    </Show>
  );
}

export function FulfillmentState(props: { value: string }) {
  const label = () => {
    const values = [
      "pending",
      "succeeded",
      "failed",
      "open",
      "refunded",
      "creating",
      "label_created",
      "shipped",
      "delivered",
      "returned",
      "cancelled",
    ] as const;
    const key = values.find((value) => value === props.value);
    return key ? t(`fulfillment.states.${key}`) : props.value;
  };
  const tone = (): Tone => {
    if (props.value === "failed") return "error";
    if (["succeeded", "refunded", "delivered"].includes(props.value)) return "success";
    if (["pending", "creating", "label_created", "shipped", "open"].includes(props.value))
      return "info";
    return "neutral";
  };
  return <Badge tone={tone()}>{label()}</Badge>;
}

export function useFulfillmentRefresh() {
  const qc = useQueryClient();
  // Capture the tenant at component creation, so a late mutation cannot invalidate another shop.
  const keys = ["order", "orders", "withdrawals", "payment-exceptions", "inventory"].map((key) =>
    tenantKey(key),
  );
  return () => Promise.all(keys.map((queryKey) => qc.invalidateQueries({ queryKey })));
}

export function downloadTab(): Window {
  const tab = window.open("about:blank", "_blank");
  if (!tab) throw new ApiError(0, "popup_blocked");
  tab.opener = null;
  return tab;
}

export function showDownload(tab: Window, url: string) {
  const safe = safeDownloadUrl(url);
  if (!safe) throw new ApiError(0, "invalid_download_url");
  tab.location.replace(safe);
}

export const labelReady = (shipment: Schemas["ShipmentView"]) =>
  shipment.has_label && shipment.status !== "cancelled";

export function LabelDownload(props: { orderId: string; size?: ButtonSize }) {
  return (
    <DownloadButton
      size={props.size}
      label={t("fulfillment.downloadLabel")}
      read={(signal) =>
        unwrap(
          api.GET("/admin/v1/orders/{id}/shipment/label", {
            params: { header: tenantHeader(), path: { id: props.orderId } },
            signal,
          }),
        )
      }
    />
  );
}

/** Fetch a new presigned URL on every click. It never enters the query cache or component state. */
export function DownloadButton(props: {
  label: string;
  disabled?: boolean;
  size?: ButtonSize;
  read: (signal: AbortSignal) => Promise<{ url: string }>;
}) {
  const [pending, setPending] = createSignal(false);
  const [error, setError] = createSignal<unknown>();
  let controller: AbortController | undefined;
  let tab: Window | undefined;
  onCleanup(() => {
    controller?.abort();
    if (pending()) tab?.close();
  });
  const download = async () => {
    if (pending()) return;
    setError(undefined);
    setPending(true);
    controller = new AbortController();
    try {
      tab = undefined;
      tab = downloadTab();
      const result = await props.read(controller.signal);
      controller.signal.throwIfAborted();
      showDownload(tab, result.url);
    } catch (error) {
      tab?.close();
      if (!controller.signal.aborted) setError(error);
    } finally {
      setPending(false);
    }
  };
  return (
    <div class="grid justify-items-start gap-1">
      <Button
        size={props.size}
        icon="download"
        disabled={props.disabled}
        loading={pending()}
        onClick={() => void download()}
      >
        {props.label}
      </Button>
      <ApiProblem error={error()} />
    </div>
  );
}
