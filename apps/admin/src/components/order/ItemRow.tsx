import { Button, TextField } from "@platform/ui";
import { Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import { ProductThumb } from "../ProductThumb.tsx";
import { viewMoney } from "./shared.tsx";

export function ItemRow(props: {
  name: string;
  sku: string;
  image?: string | null;
  price?: Schemas["MoneyView"];
  quantity: string;
  onQuantity: (quantity: string) => void;
  hint?: string;
  error?: string | false;
  action: string;
  back?: boolean;
  onAction: () => void;
}) {
  return (
    <li class="flex flex-wrap items-start gap-x-3 gap-y-2 py-3 first:pt-0 last:pb-0">
      <ProductThumb image={props.image} />
      <div class="min-w-40 flex-1 text-sm">
        <p class="wrap-anywhere font-semibold text-heading">{props.name}</p>
        <p class="text-xs text-muted-foreground">
          <span class="font-mono">{props.sku}</span>
          <Show when={props.price}>{(price) => <span>{` · ${viewMoney(price())}`}</span>}</Show>
        </p>
      </div>
      <TextField
        class="w-32"
        hideLabel
        label={t("newOrder.quantityOf", { name: props.name })}
        inputMode="numeric"
        inputClass="figures text-right"
        autocomplete="off"
        value={props.quantity}
        onChange={props.onQuantity}
        description={props.error ? undefined : props.hint}
        error={props.error}
      />
      <Button
        iconOnly
        category="tertiary"
        icon={props.back ? "retry" : "remove"}
        aria-label={props.action}
        onClick={() => props.onAction()}
      />
    </li>
  );
}
