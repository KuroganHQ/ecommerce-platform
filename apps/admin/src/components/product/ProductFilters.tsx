import {
  Button,
  Checkbox,
  errorClass,
  FilterBar,
  type FilterField,
  FilterOptions,
  SelectField,
  TextField,
} from "@platform/ui";
import { createSignal, Show } from "solid-js";
import { contentLocales, locale, t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import { type Change, rangeText } from "../../lib/filter-params.ts";
import { formatMoney, minorToInput, parseMoney } from "../../lib/money.ts";
import { type ProductFilter, STATUSES } from "../../lib/product-filter.ts";
import { categoryOptions, useBrands, useCategoryTree, useMarkets } from "../../lib/queries.ts";
import { backorderField, stockField } from "./stock-fields.tsx";

export function ProductFilters(props: {
  filter: ProductFilter;
  inView: boolean;
  onChange: Change<ProductFilter>;
}) {
  const markets = useMarkets();
  const brands = useBrands();
  const tree = useCategoryTree();
  const categories = () => categoryOptions(tree.data?.items ?? [], contentLocales());
  const market = () => markets.data?.items.find((m) => m.id === props.filter.market_id);
  const price = () => {
    const { price_min, price_max } = props.filter;
    if (price_min === undefined && price_max === undefined) return undefined;
    const sold = market();
    if (!sold) return "…";
    const money = (minor: number | undefined) =>
      minor === undefined ? undefined : formatMoney(minor, sold.currency, locale());
    const range = rangeText(money(price_min), money(price_max));
    return (markets.data?.items.length ?? 0) > 1 ? `${range}, ${sold.name}` : range;
  };
  const fields: readonly FilterField[] = [
    {
      id: "status",
      get label() {
        return t("products.status");
      },
      get value() {
        return props.filter.status?.map((status) => t(`status.${status}`));
      },
      onClear: () => props.onChange({ status: undefined }),
      content: () => (
        <FilterOptions
          label={t("products.status")}
          value={props.filter.status}
          options={STATUSES.map((value) => ({ value, label: t(`status.${value}`) }))}
          onChange={(status) => props.onChange({ status })}
        />
      ),
    },
    stockField(
      () => props.filter.stock,
      (stock) => props.onChange({ stock }),
    ),
    {
      id: "category",
      get label() {
        return t("products.category");
      },
      get value() {
        return props.filter.category_id?.map(
          (id) =>
            categories()
              .find((c) => c.value === id)
              ?.label.replace(/^(— )+/, "") ?? "…",
        );
      },
      onClear: () => props.onChange({ category_id: undefined }),
      content: () => (
        <FilterOptions
          label={t("products.category")}
          value={props.filter.category_id}
          options={categories()}
          onChange={(category_id) => props.onChange({ category_id })}
        />
      ),
    },
    {
      id: "brand",
      get label() {
        return t("products.filter.brand");
      },
      get value() {
        return props.filter.brand;
      },
      onClear: () => props.onChange({ brand: undefined }),
      content: () => (
        <Show
          when={brands.data?.items.length !== 0}
          fallback={<p class="text-sm">{t("products.filter.noBrands")}</p>}
        >
          <FilterOptions
            label={t("products.filter.brand")}
            value={props.filter.brand}
            options={(brands.data?.items ?? []).map((value) => ({ value, label: value }))}
            onChange={(brand) => props.onChange({ brand })}
          />
        </Show>
      ),
    },
    {
      id: "price",
      get label() {
        return t("products.filter.price");
      },
      get value() {
        return price();
      },
      onClear: () =>
        props.onChange({ market_id: undefined, price_min: undefined, price_max: undefined }),
      content: () => (
        <PriceForm
          filter={props.filter}
          markets={markets.data?.items ?? []}
          onChange={props.onChange}
        />
      ),
    },
    {
      id: "picture",
      get label() {
        return t("products.filter.picture");
      },
      get value() {
        return props.filter.missing_picture ? t("products.filter.missing") : undefined;
      },
      onClear: () => props.onChange({ missing_picture: undefined }),
      content: () => (
        <Checkbox
          label={t("products.filter.missingOnly")}
          checked={props.filter.missing_picture === true}
          onChange={(on) => props.onChange({ missing_picture: on || undefined })}
        />
      ),
    },
    backorderField(
      () => props.filter.allow_backorder,
      (allow_backorder) => props.onChange({ allow_backorder }),
    ),
  ];
  return (
    <FilterBar
      label={t("products.filter.title")}
      addLabel={t("orders.filter.add")}
      doneLabel={t("orders.filter.done")}
      removeLabel={(name) => t("orders.filter.remove", { name })}
      fields={fields}
      viewFields={props.inView ? ["status", "stock", "backorder"] : []}
    />
  );
}

function PriceForm(props: {
  filter: ProductFilter;
  markets: readonly Schemas["Market"][];
  onChange: Change<ProductFilter>;
}) {
  const [chosen, setChosen] = createSignal(props.filter.market_id);
  const market = () =>
    props.markets.find((m) => m.id === chosen()) ??
    props.markets.find((m) => m.is_default) ??
    props.markets[0];
  const [min, setMin] = createSignal(minorToInput(props.filter.price_min));
  const [max, setMax] = createSignal(minorToInput(props.filter.price_max));
  const [error, setError] = createSignal<string>();
  const apply = () => {
    const [from, to] = [min(), max()].map((s) => (s.trim() ? parseMoney(s) : undefined));
    if (from === null || to === null) return setError(t("errors.invalid_amount"));
    if (from !== undefined && to !== undefined && from > to)
      return setError(t("orders.filter.reversed"));
    setError(undefined);
    const bounded = from !== undefined || to !== undefined;
    props.onChange({
      market_id: bounded ? market()?.id : undefined,
      price_min: from,
      price_max: to,
    });
  };
  const amount = (label: string) => `${label} (${market()?.currency ?? ""})`;
  return (
    <form
      class="flex flex-col gap-3"
      onSubmit={(e) => {
        e.preventDefault();
        apply();
      }}
    >
      <Show when={props.markets.length > 1}>
        <SelectField
          label={t("orders.filter.market")}
          value={market()?.id ?? ""}
          options={props.markets.map((m) => ({ value: m.id, label: m.name }))}
          onChange={setChosen}
        />
      </Show>
      <TextField
        label={amount(t("orders.filter.from"))}
        inputMode="decimal"
        value={min()}
        onChange={setMin}
      />
      <TextField
        label={amount(t("orders.filter.to"))}
        inputMode="decimal"
        value={max()}
        onChange={setMax}
      />
      <Show when={error()}>
        <p role="alert" class={errorClass}>
          {error()}
        </p>
      </Show>
      <Button type="submit" class="self-start">
        {t("orders.filter.apply")}
      </Button>
    </form>
  );
}
