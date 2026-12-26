import { t, tn } from "@platform/storefront-sdk/format";
import { onMount } from "solid-js";
import { BillLines, BillRows, type BillView } from "./Bill";

export default function SummaryBar(props: {
  m: Record<string, string>;
  locale: string;
  bill: BillView;
  shopUrl: string;
}) {
  const m = props.m;
  let bar!: HTMLDetailsElement;
  onMount(() => {
    bar.addEventListener("focusout", (e) => {
      if (e.relatedTarget instanceof Node && !bar.contains(e.relatedTarget)) bar.open = false;
    });
    bar.addEventListener("keydown", (e) => {
      if (e.key !== "Escape" || !bar.open) return;
      bar.open = false;
      bar.querySelector("summary")?.focus();
    });
  });
  return (
    <details
      ref={bar}
      data-summary-bar
      class="group sticky top-0 z-10 -mx-4 mb-4 border-y border-border bg-card md:hidden"
    >
      <summary class="flex min-h-12 cursor-pointer list-none items-center justify-between gap-3 px-4 py-2 text-sm focus-visible:-outline-offset-2 [&::-webkit-details-marker]:hidden">
        <span class="flex min-w-0 items-center gap-1.5 text-identity-ink">
          <span class="underline">
            {t(m, "checkout.summary")}:{" "}
            {tn(m, props.locale, "cart.items", props.bill.cart.item_count)}
          </span>
          <svg viewBox="0 0 12 12" class="size-3 shrink-0 group-open:rotate-180" aria-hidden="true">
            <path d="M2 4l4 4 4-4" fill="none" stroke="currentColor" stroke-width="1.8" />
          </svg>
        </span>
        <span class="shrink-0 text-base font-bold tabular-nums" data-testid="bar-total">
          <span class="sr-only">{t(m, "cart.total")} </span>
          {props.bill.totals.total.formatted}
        </span>
      </summary>
      <div class="absolute inset-x-0 top-full max-h-[60dvh] overflow-y-auto border-y border-border bg-card p-4 shadow-lg">
        <BillLines bill={props.bill} />
        <a href={props.shopUrl} class="mt-2 inline-block text-sm text-identity-ink underline">
          {t(m, "checkout.edit_cart")}
        </a>
        <dl class="mt-3 grid gap-1 border-t border-border pt-3 text-sm">
          <BillRows m={m} bill={props.bill} />
        </dl>
      </div>
    </details>
  );
}
