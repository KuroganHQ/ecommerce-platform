import { FilterBar, type FilterBarSlots } from "@platform/ui";
import { splitProps } from "solid-js";
import { t } from "../../i18n/index.ts";
import type { Change } from "../../lib/filter-params.ts";
import type { LevelFilter } from "../../lib/product-filter.ts";
import { backorderField, stockField } from "./stock-fields.tsx";

export function StockFilters(
  props: { filter: LevelFilter; onChange: Change<LevelFilter> } & FilterBarSlots,
) {
  const [, slots] = splitProps(props, ["filter", "onChange"]);
  const fields = [
    stockField(
      () => props.filter.state,
      (state) => props.onChange({ state }),
    ),
    backorderField(
      () => props.filter.allow_backorder,
      (allow_backorder) => props.onChange({ allow_backorder }),
    ),
  ];
  return (
    <FilterBar
      {...slots}
      label={t("inventory.filterTitle")}
      addLabel={t("orders.filter.add")}
      doneLabel={t("orders.filter.done")}
      removeLabel={(name) => t("orders.filter.remove", { name })}
      fields={fields}
    />
  );
}
