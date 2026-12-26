import { Badge } from "@platform/ui";
import { A } from "@solidjs/router";
import { Show } from "solid-js";
import { plural, productName, t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";

const FULL_BAR_PIECES = 20;

export function ProductStock(props: { product: Schemas["ProductSummary"] }) {
  const stock = () => props.product.stock;
  const soldOut = () => (stock() ?? 0) <= 0;
  const filled = () =>
    Math.min(100, ((stock() ?? 0) / props.product.variant_count / FULL_BAR_PIECES) * 100);
  const warning = () => {
    const { sold_out_variants, low_variants, variant_count } = props.product;
    if (sold_out_variants > 0) return plural("products.soldOutVariants", sold_out_variants);
    if (low_variants === 0) return undefined;
    return variant_count > 1
      ? plural("products.lowVariants", low_variants)
      : t("inventory.levels.low");
  };
  return (
    <A
      href={`/inventory?product=${props.product.id}`}
      class="group inline-flex min-w-11 flex-col items-end justify-center gap-0.5 max-md:min-h-11"
      classList={{ "text-muted-foreground": stock() == null }}
    >
      <Show when={stock() != null} fallback={t("inventory.untracked")}>
        <span class="flex items-center gap-2.5">
          <span
            aria-hidden="true"
            class="hidden h-1.5 w-18 overflow-hidden rounded-full bg-track @2xl:block"
          >
            <span
              class="block h-full rounded-full"
              classList={{ "bg-warning-600": !!warning(), "bg-chart-bar": !warning() }}
              style={{ width: `${soldOut() ? 0 : Math.max(filled(), 6)}%` }}
            />
          </span>
          <span class="text-right @2xl:min-w-34">
            <Show
              when={!soldOut()}
              fallback={<Badge tone="warning">{t("inventory.soldOut")}</Badge>}
            >
              <span class="figures group-hover:text-accent-700 group-hover:underline">
                {stock()}
                <Show when={props.product.variant_count > 1}>
                  <span class="hidden @2xl:inline">
                    {" "}
                    {plural("products.inVariants", props.product.variant_count)}
                  </span>
                </Show>
              </span>
            </Show>
          </span>
        </span>
        <Show when={!soldOut() && warning()}>
          {(text) => <span class="text-xs font-semibold text-warning-700">{text()}</span>}
        </Show>
      </Show>
      <span class="sr-only">: {productName(props.product.name)}</span>
    </A>
  );
}
