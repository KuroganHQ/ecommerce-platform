import { t } from "@platform/storefront-sdk/format";
import type { CheckoutView } from "@platform/storefront-sdk/types";
import { For, Show } from "solid-js";
import { vatLabel } from "../lib/checkout-steps";

type M = Record<string, string>;
export type BillView = Pick<
  CheckoutView,
  "cart" | "totals" | "vat_decision" | "shipping_method_id"
>;

export function BillLines(props: { bill: Pick<BillView, "cart"> }) {
  return (
    <ul class="grid gap-2 text-sm">
      <For each={props.bill.cart.lines}>
        {(l) => (
          <li class="flex justify-between gap-2">
            <span class="min-w-0 [overflow-wrap:anywhere]">
              {l.quantity}× {l.product_name}
              <Show when={l.variant_label}>
                <span class="text-muted-foreground"> ({l.variant_label})</span>
              </Show>
            </span>
            <span class="shrink-0 tabular-nums">{l.total.formatted}</span>
          </li>
        )}
      </For>
    </ul>
  );
}

export function BillRows(props: { m: M; bill: BillView }) {
  const m = props.m;
  const totals = () => props.bill.totals;
  return (
    <>
      <Row label={t(m, "checkout.subtotal")} value={totals().subtotal.formatted} />
      <Show when={totals().discount.amount_minor > 0}>
        <Row
          class="text-sale"
          label={`${t(m, "cart.discount")}${props.bill.cart.coupon ? ` (${props.bill.cart.coupon.code})` : ""}`}
          value={`−${totals().discount.formatted}`}
        />
      </Show>
      <Row
        label={t(m, "checkout.shipping")}
        value={
          props.bill.shipping_method_id
            ? totals().shipping.formatted
            : t(m, "checkout.shipping_not_chosen")
        }
      />
      <Show when={totals().payment_fee.amount_minor !== 0}>
        <Row label={t(m, "checkout.payment_fee")} value={totals().payment_fee.formatted} />
      </Show>
      <For each={totals().vat}>
        {(r) => (
          <Row
            class="text-muted-foreground"
            label={vatLabel(m, props.bill.vat_decision, r.rate)}
            value={r.vat.formatted}
          />
        )}
      </For>
    </>
  );
}

function Row(props: { label: string; value: string; class?: string }) {
  return (
    <div class={`flex justify-between gap-2 ${props.class ?? ""}`}>
      <dt class="min-w-0 [overflow-wrap:anywhere]">{props.label}</dt>
      <dd class="shrink-0 tabular-nums">{props.value}</dd>
    </div>
  );
}
