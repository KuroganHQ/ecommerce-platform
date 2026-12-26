import { type FilterField, FilterOptions } from "@platform/ui";
import { t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import { STOCK_LEVELS } from "../../lib/product-filter.ts";
import { choiceField } from "../filter-fields.tsx";

type Level = Schemas["StockFilter"];

export const stockField = (
  value: () => Level[] | undefined,
  onChange: (levels: Level[] | undefined) => void,
): FilterField => ({
  id: "stock",
  get label() {
    return t("products.filter.stock");
  },
  get value() {
    return value()?.map((level) => t(`inventory.levels.${level}`));
  },
  onClear: () => onChange(undefined),
  content: () => (
    <FilterOptions
      label={t("products.filter.stock")}
      value={value()}
      options={STOCK_LEVELS.map((level) => ({
        value: level,
        label: t(`inventory.levelHints.${level}`),
      }))}
      onChange={onChange}
    />
  ),
});

export const backorderField = (
  value: () => boolean | undefined,
  onChange: (allowed: boolean | undefined) => void,
) =>
  choiceField(
    { id: "backorder", label: "inventory.backorderOn" },
    { yes: "common.yes", no: "common.no" },
    value,
    onChange,
  );
