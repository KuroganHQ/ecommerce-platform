import {
  Button,
  errorClass,
  FilterBar,
  type FilterField,
  FilterOptions,
  SelectField,
  TextField,
} from "@platform/ui";
import { createSignal, createUniqueId, type JSX, Show } from "solid-js";
import { locale, t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import { CURRENCIES, formatMoney, minorToInput, parseMoney } from "../../lib/money.ts";
import {
  ORDER_STATUSES,
  type OrderFilter,
  PAYMENT_METHODS,
  PAYMENT_STATUSES,
  rangeText,
} from "../../lib/order-filter.ts";
import { useMarkets } from "../../lib/queries.ts";
import { DateInput } from "../DateInput.tsx";

type Change = (change: { [K in keyof OrderFilter]?: OrderFilter[K] | undefined }) => void;

const day = (iso: string | undefined) =>
  iso
    ? new Intl.DateTimeFormat(locale(), { dateStyle: "medium", timeZone: "UTC" }).format(
        new Date(iso),
      )
    : undefined;

export function OrderFilters(props: { filter: OrderFilter; onChange: Change }) {
  const markets = useMarkets();
  const total = (minor: number | undefined) =>
    minor === undefined ? undefined : formatMoney(minor, props.filter.currency ?? "CZK", locale());
  const fields: readonly FilterField[] = [
    {
      id: "placed",
      get label() {
        return t("orders.filter.placed");
      },
      get value() {
        return rangeText(day(props.filter.placed_from), day(props.filter.placed_to));
      },
      onClear: () => props.onChange({ placed_from: undefined, placed_to: undefined }),
      content: () => <DaysForm filter={props.filter} onChange={props.onChange} />,
    },
    {
      id: "status",
      get label() {
        return t("orders.filter.status");
      },
      get value() {
        return props.filter.status ? t(`orderStatuses.${props.filter.status}`) : undefined;
      },
      onClear: () => props.onChange({ status: undefined }),
      content: () => (
        <FilterOptions
          label={t("orders.filter.status")}
          value={props.filter.status}
          options={ORDER_STATUSES.map((value) => ({ value, label: t(`orderStatuses.${value}`) }))}
          onChange={(v) => props.onChange({ status: ORDER_STATUSES.find((s) => s === v) })}
        />
      ),
    },
    {
      id: "payment_status",
      get label() {
        return t("orders.filter.paymentStatus");
      },
      get value() {
        const status = props.filter.payment_status;
        return status ? t(`paymentStatuses.${status}`) : undefined;
      },
      onClear: () => props.onChange({ payment_status: undefined }),
      content: () => (
        <FilterOptions
          label={t("orders.filter.paymentStatus")}
          value={props.filter.payment_status}
          options={PAYMENT_STATUSES.map((value) => ({
            value,
            label: t(`paymentStatuses.${value}`),
          }))}
          onChange={(v) =>
            props.onChange({ payment_status: PAYMENT_STATUSES.find((s) => s === v) })
          }
        />
      ),
    },
    {
      id: "payment_method",
      get label() {
        return t("orders.filter.paymentMethod");
      },
      get value() {
        const method = props.filter.payment_method;
        return method ? t(`paymentKinds.${method}`) : undefined;
      },
      onClear: () => props.onChange({ payment_method: undefined }),
      content: () => (
        <FilterOptions
          label={t("orders.filter.paymentMethod")}
          value={props.filter.payment_method}
          options={PAYMENT_METHODS.map((value) => ({ value, label: t(`paymentKinds.${value}`) }))}
          onChange={(v) => props.onChange({ payment_method: PAYMENT_METHODS.find((m) => m === v) })}
        />
      ),
    },
    {
      id: "market",
      get label() {
        return t("orders.filter.market");
      },
      get value() {
        const id = props.filter.market_id;
        return id ? (markets.data?.items.find((m) => m.id === id)?.name ?? "…") : undefined;
      },
      onClear: () => props.onChange({ market_id: undefined }),
      content: () => (
        <FilterOptions
          label={t("orders.filter.market")}
          value={props.filter.market_id}
          options={(markets.data?.items ?? []).map((m) => ({ value: m.id, label: m.name }))}
          onChange={(market_id) => props.onChange({ market_id })}
        />
      ),
    },
    {
      id: "total",
      get label() {
        return t("orders.filter.total");
      },
      get value() {
        return rangeText(total(props.filter.total_min), total(props.filter.total_max));
      },
      onClear: () =>
        props.onChange({ currency: undefined, total_min: undefined, total_max: undefined }),
      content: () => (
        <TotalForm
          filter={props.filter}
          currencies={CURRENCIES.filter((c) => markets.data?.items.some((m) => m.currency === c))}
          onChange={props.onChange}
        />
      ),
    },
  ];
  return (
    <FilterBar
      label={t("orders.filter.title")}
      addLabel={t("orders.filter.add")}
      doneLabel={t("orders.filter.done")}
      removeLabel={(name) => t("orders.filter.remove", { name })}
      fields={fields}
    />
  );
}

function RangeForm(props: {
  error: string | undefined;
  errorId: string;
  onSubmit: () => void;
  children: JSX.Element;
}) {
  return (
    <form
      class="flex flex-col gap-3"
      onSubmit={(e) => {
        e.preventDefault();
        props.onSubmit();
      }}
    >
      {props.children}
      <Show when={props.error}>
        <p id={props.errorId} role="alert" class={errorClass}>
          {props.error}
        </p>
      </Show>
      <Button type="submit" class="self-start">
        {t("orders.filter.apply")}
      </Button>
    </form>
  );
}

function DaysForm(props: { filter: OrderFilter; onChange: Change }) {
  const [from, setFrom] = createSignal(props.filter.placed_from ?? "");
  const [to, setTo] = createSignal(props.filter.placed_to ?? "");
  const [error, setError] = createSignal<string>();
  const errorId = createUniqueId();
  const apply = () => {
    const reversed = from() && to() && from() > to();
    setError(reversed ? t("orders.filter.reversed") : undefined);
    if (!reversed)
      props.onChange({ placed_from: from() || undefined, placed_to: to() || undefined });
  };
  return (
    <RangeForm error={error()} errorId={errorId} onSubmit={apply}>
      <DateInput
        class="w-full"
        label={t("orders.filter.from")}
        value={from()}
        errorId={error() && errorId}
        onChange={setFrom}
      />
      <DateInput
        class="w-full"
        label={t("orders.filter.to")}
        value={to()}
        errorId={error() && errorId}
        onChange={setTo}
      />
    </RangeForm>
  );
}

function TotalForm(props: {
  filter: OrderFilter;
  currencies: readonly Schemas["Currency"][];
  onChange: Change;
}) {
  const [chosen, setChosen] = createSignal(props.filter.currency);
  const currency = () => chosen() ?? props.currencies[0];
  const [min, setMin] = createSignal(minorToInput(props.filter.total_min));
  const [max, setMax] = createSignal(minorToInput(props.filter.total_max));
  const [error, setError] = createSignal<string>();
  const errorId = createUniqueId();
  const apply = () => {
    const [from, to] = [min(), max()].map((s) => (s.trim() ? parseMoney(s) : undefined));
    if (from === null || to === null) return setError(t("errors.invalid_amount"));
    if (from !== undefined && to !== undefined && from > to)
      return setError(t("orders.filter.reversed"));
    setError(undefined);
    const bounded = from !== undefined || to !== undefined;
    props.onChange({
      currency: bounded ? currency() : undefined,
      total_min: from,
      total_max: to,
    });
  };
  return (
    <RangeForm error={error()} errorId={errorId} onSubmit={apply}>
      <SelectField
        label={t("orders.filter.currency")}
        value={currency() ?? ""}
        options={props.currencies.map((value) => ({ value, label: value }))}
        onChange={(v) => setChosen(CURRENCIES.find((c) => c === v))}
      />
      <TextField
        label={t("orders.filter.from")}
        inputMode="decimal"
        value={min()}
        onChange={setMin}
      />
      <TextField
        label={t("orders.filter.to")}
        inputMode="decimal"
        value={max()}
        onChange={setMax}
      />
    </RangeForm>
  );
}
