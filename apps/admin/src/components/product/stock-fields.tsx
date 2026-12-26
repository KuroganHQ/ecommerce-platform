import { type FilterField, FilterOptions, Radio } from "@platform/ui";
import { createUniqueId, For } from "solid-js";
import { t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import { STOCK_LEVELS } from "../../lib/product-filter.ts";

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

const yesNo = (value: boolean) => t(value ? "common.yes" : "common.no");

export const backorderField = (
  value: () => boolean | undefined,
  onChange: (allowed: boolean | undefined) => void,
): FilterField => ({
  id: "backorder",
  get label() {
    return t("inventory.backorderOn");
  },
  get value() {
    const allowed = value();
    return allowed === undefined ? undefined : yesNo(allowed);
  },
  onClear: () => onChange(undefined),
  content: () => {
    const name = createUniqueId();
    return (
      <fieldset class="flex flex-col gap-2">
        <legend class="sr-only">{t("inventory.backorderOn")}</legend>
        <For each={[true, false]}>
          {(option) => (
            <Radio
              name={name}
              label={yesNo(option)}
              checked={value() === option}
              onChange={() => onChange(option)}
            />
          )}
        </For>
      </fieldset>
    );
  },
});
