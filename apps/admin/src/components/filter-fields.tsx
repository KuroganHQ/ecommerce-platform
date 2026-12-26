import {
  Button,
  Checkbox,
  errorClass,
  type FilterField,
  FilterOptions,
  Radio,
  SelectField,
  TextField,
} from "@platform/ui";
import { createSignal, createUniqueId, For, type JSX, Show } from "solid-js";
import { LOCALES, type Locale, locale, type TextKey, t } from "../i18n/index.ts";
import { rangeText } from "../lib/filter-params.ts";
import { CURRENCIES, type Currency, formatMoney, minorToInput, parseMoney } from "../lib/money.ts";
import { useMarkets } from "../lib/queries.ts";
import { DateInput } from "./DateInput.tsx";

type Named = { id: string; label: TextKey; hint?: TextKey };
type Bounds<T> = readonly [from: T | undefined, to: T | undefined];

const day = (iso: string | undefined) =>
  iso
    ? new Intl.DateTimeFormat(locale(), { dateStyle: "medium", timeZone: "UTC" }).format(
        new Date(iso),
      )
    : undefined;

export function optionsField<T extends string>(
  name: Named,
  options: () => readonly { value: T; label: string }[],
  value: () => readonly T[] | undefined,
  onChange: (values: T[] | undefined) => void,
): FilterField {
  const chosen = (v: T) => options().find((option) => option.value === v)?.label ?? "…";
  return {
    id: name.id,
    get label() {
      return t(name.label);
    },
    get value() {
      return value()?.map(chosen);
    },
    onClear: () => onChange(undefined),
    content: () => (
      <FilterOptions
        label={t(name.label)}
        value={value()}
        options={options()}
        onChange={onChange}
      />
    ),
  };
}

export function marketField(
  value: () => readonly string[] | undefined,
  onChange: (ids: string[] | undefined) => void,
): FilterField {
  const markets = useMarkets();
  return optionsField(
    { id: "market", label: "orders.filter.market" },
    () => (markets.data?.items ?? []).map((m) => ({ value: m.id, label: m.name })),
    value,
    onChange,
  );
}

export const languageField = (
  value: () => readonly Locale[] | undefined,
  onChange: (locales: Locale[] | undefined) => void,
) =>
  optionsField(
    { id: "language", label: "customers.language" },
    () => LOCALES.map((l) => ({ value: l, label: t(`common.locale_${l}`) })),
    value,
    onChange,
  );

export function pickField<T extends string>(
  name: Named,
  options: () => readonly { value: T; label: string }[],
  value: () => T | undefined,
  onChange: (value: T | undefined) => void,
): FilterField {
  return {
    id: name.id,
    get label() {
      return t(name.label);
    },
    get value() {
      return options().find((option) => option.value === value())?.label;
    },
    onClear: () => onChange(undefined),
    content: () => {
      const group = createUniqueId();
      return (
        <fieldset class="flex flex-col gap-2">
          <legend class="sr-only">{t(name.label)}</legend>
          <For each={options()}>
            {(option) => (
              <Radio
                name={group}
                label={option.label}
                checked={value() === option.value}
                onChange={() => onChange(option.value)}
              />
            )}
          </For>
          <Hint text={name.hint} />
        </fieldset>
      );
    },
  };
}

export function choiceField(
  name: Named,
  words: { yes: TextKey; no: TextKey },
  value: () => boolean | undefined,
  onChange: (value: boolean | undefined) => void,
): FilterField {
  const chosen = () => {
    const v = value();
    return v === undefined ? undefined : v ? "yes" : "no";
  };
  return pickField<"yes" | "no">(
    name,
    () => [
      { value: "yes", label: t(words.yes) },
      { value: "no", label: t(words.no) },
    ],
    chosen,
    (picked) => onChange(picked && picked === "yes"),
  );
}

export function flagField(
  name: { id: string; label: TextKey; option: TextKey; chosen?: TextKey },
  value: () => boolean | undefined,
  onChange: (value: true | undefined) => void,
): FilterField {
  return {
    id: name.id,
    get label() {
      return t(name.label);
    },
    get value() {
      return value() ? t(name.chosen ?? "common.yes") : undefined;
    },
    onClear: () => onChange(undefined),
    content: () => (
      <Checkbox
        label={t(name.option)}
        checked={value() === true}
        onChange={(on) => onChange(on || undefined)}
      />
    ),
  };
}

export function daysField(
  name: Named,
  value: () => Bounds<string>,
  onChange: (...bounds: Bounds<string>) => void,
): FilterField {
  return {
    id: name.id,
    get label() {
      return t(name.label);
    },
    get value() {
      const [from, to] = value();
      return rangeText(day(from), day(to));
    },
    onClear: () => onChange(undefined, undefined),
    content: () => {
      const [from, setFrom] = createSignal(value()[0] ?? "");
      const [to, setTo] = createSignal(value()[1] ?? "");
      return (
        <RangeForm
          hint={name.hint}
          read={() => [from() || undefined, to() || undefined]}
          onApply={onChange}
        >
          {(errorId) => (
            <>
              <DateInput
                class="w-full"
                label={t("orders.filter.from")}
                value={from()}
                errorId={errorId()}
                onChange={setFrom}
              />
              <DateInput
                class="w-full"
                label={t("orders.filter.to")}
                value={to()}
                errorId={errorId()}
                onChange={setTo}
              />
            </>
          )}
        </RangeForm>
      );
    },
  };
}

export function numbersField(
  name: Named,
  value: () => Bounds<number>,
  onChange: (...bounds: Bounds<number>) => void,
): FilterField {
  const parse = (text: string) => {
    if (!text.trim()) return undefined;
    return /^\d{1,9}$/.test(text.trim()) ? Number(text) : null;
  };
  return {
    id: name.id,
    get label() {
      return t(name.label);
    },
    get value() {
      const [from, to] = value();
      return rangeText(from?.toString(), to?.toString());
    },
    onClear: () => onChange(undefined, undefined),
    content: () => {
      const [from, setFrom] = createSignal(value()[0]?.toString() ?? "");
      const [to, setTo] = createSignal(value()[1]?.toString() ?? "");
      return (
        <RangeForm
          hint={name.hint}
          read={() => {
            const [min, max] = [parse(from()), parse(to())];
            return min === null || max === null ? "lists.wholeNumber" : [min, max];
          }}
          onApply={onChange}
        >
          {() => (
            <>
              <TextField
                label={t("orders.filter.from")}
                inputMode="numeric"
                value={from()}
                onChange={setFrom}
              />
              <TextField
                label={t("orders.filter.to")}
                inputMode="numeric"
                value={to()}
                onChange={setTo}
              />
            </>
          )}
        </RangeForm>
      );
    },
  };
}

type Amount = readonly [
  currency: Currency | undefined,
  min: number | undefined,
  max: number | undefined,
];

export function amountField(
  name: Named,
  value: () => Amount,
  onChange: (...amount: Amount) => void,
): FilterField {
  const money = (minor: number | undefined) =>
    minor === undefined ? undefined : formatMoney(minor, value()[0] ?? "CZK", locale());
  return {
    id: name.id,
    get label() {
      return t(name.label);
    },
    get value() {
      const [, min, max] = value();
      return rangeText(money(min), money(max));
    },
    onClear: () => onChange(undefined, undefined, undefined),
    content: () => {
      const markets = useMarkets();
      const options = () =>
        CURRENCIES.filter(
          (c) => c === value()[0] || markets.data?.items.some((m) => m.currency === c),
        );
      const [chosen, setChosen] = createSignal(value()[0]);
      const currency = () => chosen() ?? options()[0];
      const [min, setMin] = createSignal(minorToInput(value()[1]));
      const [max, setMax] = createSignal(minorToInput(value()[2]));
      return (
        <RangeForm
          hint={name.hint}
          read={() => {
            const [from, to] = [min(), max()].map((s) => (s.trim() ? parseMoney(s) : undefined));
            return from === null || to === null ? "errors.invalid_amount" : [from, to];
          }}
          onApply={(from, to) =>
            onChange(from === undefined && to === undefined ? undefined : currency(), from, to)
          }
        >
          {() => (
            <>
              <SelectField
                label={t("orders.filter.currency")}
                value={currency() ?? ""}
                options={options().map((c) => ({ value: c, label: c }))}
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
            </>
          )}
        </RangeForm>
      );
    },
  };
}

function Hint(props: { text: TextKey | undefined }) {
  return (
    <Show when={props.text}>
      {(text) => <p class="text-xs text-muted-foreground">{t(text())}</p>}
    </Show>
  );
}

function RangeForm<T extends string | number>(props: {
  hint: TextKey | undefined;
  read: () => Bounds<T> | TextKey;
  onApply: (...bounds: Bounds<T>) => void;
  children: (errorId: () => string | undefined) => JSX.Element;
}) {
  const [error, setError] = createSignal<TextKey>();
  const errorId = createUniqueId();
  const apply = () => {
    const bounds = props.read();
    if (typeof bounds === "string") return setError(bounds);
    const [from, to] = bounds;
    if (from !== undefined && to !== undefined && from > to)
      return setError("orders.filter.reversed");
    setError(undefined);
    props.onApply(from, to);
  };
  return (
    <form
      class="flex flex-col gap-3"
      onSubmit={(e) => {
        e.preventDefault();
        apply();
      }}
    >
      {props.children(() => (error() ? errorId : undefined))}
      <Hint text={props.hint} />
      <Show when={error()}>
        {(text) => (
          <p id={errorId} role="alert" class={errorClass}>
            {t(text())}
          </p>
        )}
      </Show>
      <Button type="submit" class="self-start">
        {t("orders.filter.apply")}
      </Button>
    </form>
  );
}
