import { FilterBar, type FilterBarSlots, type FilterField } from "@platform/ui";
import { splitProps } from "solid-js";
import { t } from "../../i18n/index.ts";
import type { Change } from "../../lib/filter-params.ts";
import {
  ORDER_STATUSES,
  type OrderFilter,
  PAYMENT_METHODS,
  PAYMENT_STATUSES,
} from "../../lib/order-filter.ts";
import { amountField, daysField, marketField, optionsField } from "../filter-fields.tsx";

export function OrderFilters(
  props: { filter: OrderFilter; onChange: Change<OrderFilter> } & FilterBarSlots,
) {
  const [, slots] = splitProps(props, ["filter", "onChange"]);
  const fields: readonly FilterField[] = [
    daysField(
      { id: "placed", label: "orders.filter.placed" },
      () => [props.filter.placed_from, props.filter.placed_to],
      (placed_from, placed_to) => props.onChange({ placed_from, placed_to }),
    ),
    optionsField(
      { id: "status", label: "orders.filter.status" },
      () => ORDER_STATUSES.map((value) => ({ value, label: t(`orderStatuses.${value}`) })),
      () => props.filter.status,
      (status) => props.onChange({ status }),
    ),
    optionsField(
      { id: "payment_status", label: "orders.filter.paymentStatus" },
      () => PAYMENT_STATUSES.map((value) => ({ value, label: t(`paymentStatuses.${value}`) })),
      () => props.filter.payment_status,
      (payment_status) => props.onChange({ payment_status }),
    ),
    optionsField(
      { id: "payment_method", label: "orders.filter.paymentMethod" },
      () => PAYMENT_METHODS.map((value) => ({ value, label: t(`paymentKinds.${value}`) })),
      () => props.filter.payment_method,
      (payment_method) => props.onChange({ payment_method }),
    ),
    marketField(
      () => props.filter.market_id,
      (market_id) => props.onChange({ market_id }),
    ),
    amountField(
      { id: "total", label: "orders.filter.total" },
      () => [props.filter.currency, props.filter.total_min, props.filter.total_max],
      (currency, total_min, total_max) => props.onChange({ currency, total_min, total_max }),
    ),
  ];
  return (
    <FilterBar
      {...slots}
      label={t("orders.filter.title")}
      addLabel={t("orders.filter.add")}
      doneLabel={t("orders.filter.done")}
      removeLabel={(name) => t("orders.filter.remove", { name })}
      fields={fields}
    />
  );
}
