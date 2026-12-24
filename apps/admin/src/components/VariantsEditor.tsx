import {
  Alert,
  Button,
  Checkbox,
  Collapse,
  Icon,
  radioClass,
  SelectField,
  TextField,
} from "@platform/ui";
import { createMemo, createSignal, For, Index, type JSX, Show } from "solid-js";
import { contentLocales, errorMessage, plural, t } from "../i18n/index.ts";
import {
  CONTENT_LOCALES,
  compactI18n,
  eanValid,
  isNew,
  newKey,
  type OptionDraft,
  type VariantDraft,
  variantMatrix,
  variantsMatchOptions,
} from "../lib/product-form.ts";
import { hexOf } from "../lib/themes.ts";
import { Th, tableClass } from "./Page.tsx";

function label(names: Record<string, string>): string {
  for (const l of contentLocales()) if (names[l]) return names[l];
  return Object.values(names)[0] ?? "";
}

/** "Red / M", or undefined when the variant does not have exactly one value of every option. */
export function variantLabel(
  options: readonly OptionDraft[],
  v: Pick<VariantDraft, "values">,
): string | undefined {
  if (Object.keys(v.values).length !== options.length) return undefined;
  if (options.length === 0) return t("editor.wholeProduct");
  const values = options.map((o) => o.values.find((x) => x.key === v.values[o.key]));
  if (values.includes(undefined)) return undefined;
  return values.map((x) => label(x?.name_i18n ?? {}) || "…").join(" / ");
}

function Cell(props: { name: string; class?: string; folded?: boolean; children: JSX.Element }) {
  return (
    <td
      class={`${props.folded ? "hidden" : "flex"} items-center gap-3 py-1 @xl:table-cell @xl:px-3 @xl:py-1 ${props.class ?? ""}`}
    >
      <span aria-hidden="true" class="w-20 shrink-0 text-sm text-muted-foreground @xl:hidden">
        {props.name}
      </span>
      <div class="min-w-0 flex-1">{props.children}</div>
    </td>
  );
}
const rowClass = "relative block px-3 py-3 @xl:table-row @xl:p-0";
const headClass = "hidden @xl:table-header-group";
const bodyClass = "block @xl:table-row-group";
const stackedTable = `${tableClass} block @xl:table`;

function OptionEditor(props: {
  option: OptionDraft;
  index: number;
  invalid: boolean;
  onChange: (o: OptionDraft) => void;
  onRemove: () => void;
}) {
  const heading = () => label(props.option.name_i18n) || `#${props.index + 1}`;
  const unnamed = Object.keys(compactI18n(props.option.name_i18n)).length === 0;
  const [open, setOpen] = createSignal(unnamed);
  const [coloured, setColoured] = createSignal(props.option.values.some((v) => v.swatch));
  const setName = (l: string, v: string) =>
    props.onChange({ ...props.option, name_i18n: { ...props.option.name_i18n, [l]: v } });
  const setValue = (vi: number, l: string, v: string) => {
    const values = props.option.values.map((val, j) =>
      j === vi ? { ...val, name_i18n: { ...val.name_i18n, [l]: v } } : val,
    );
    props.onChange({ ...props.option, values });
  };
  const setSwatch = (vi: number, swatch: string) =>
    props.onChange({
      ...props.option,
      values: props.option.values.map((val, j) => (j === vi ? { ...val, swatch } : val)),
    });
  const showColours = (on: boolean) => {
    setColoured(on);
    if (!on)
      props.onChange({
        ...props.option,
        values: props.option.values.map(({ swatch, ...v }) => v),
      });
  };
  const addValue = () =>
    props.onChange({
      ...props.option,
      values: [...props.option.values, { key: newKey(), name_i18n: {} }],
    });
  return (
    <Collapse
      class="rounded-md border border-border px-3 py-1"
      open={open() || props.invalid}
      onToggle={setOpen}
      summary={
        <span class="min-w-0 truncate">
          {heading()}
          <span class="font-normal text-muted-foreground">
            {" · "}
            {props.option.values.map((v) => label(v.name_i18n) || "…").join(", ")}
          </span>
        </span>
      }
    >
      <fieldset class="-ml-5 flex min-w-0 flex-col gap-4 pb-2">
        <legend class="sr-only">{heading()}</legend>
        <div class="grid gap-4 @xl:grid-cols-3">
          <For each={CONTENT_LOCALES}>
            {(l) => (
              <TextField
                label={`${t("editor.optionName")} (${l})`}
                value={props.option.name_i18n[l] ?? ""}
                onChange={(v) => setName(l, v)}
                maxLength={100}
              />
            )}
          </For>
        </div>
        <div class="rounded-md border border-border">
          <table class={stackedTable}>
            <thead class={headClass}>
              <tr>
                <For each={CONTENT_LOCALES}>
                  {(l) => <Th>{`${t("editor.optionValues")} (${l})`}</Th>}
                </For>
                <Show when={coloured()}>
                  <Th>{t("editor.swatch")}</Th>
                </Show>
                <Th srOnly>{t("common.actions")}</Th>
              </tr>
            </thead>
            <tbody class={bodyClass}>
              <Index each={props.option.values}>
                {(val, vi) => (
                  <tr class={rowClass}>
                    <For each={CONTENT_LOCALES}>
                      {(l) => (
                        <Cell name={t(`common.locale_${l}`)}>
                          <TextField
                            hideLabel
                            label={`${heading()}: ${t("editor.optionValues")} ${vi + 1} (${l})`}
                            value={val().name_i18n[l] ?? ""}
                            onChange={(v) => setValue(vi, l, v)}
                            maxLength={100}
                          />
                        </Cell>
                      )}
                    </For>
                    <Show when={coloured()}>
                      <Cell name={t("editor.swatch")}>
                        <div class="flex items-start gap-2">
                          <input
                            type="color"
                            aria-label={`${heading()}: ${t("editor.pickSwatch")} ${vi + 1}`}
                            value={hexOf(val().swatch ?? "") ?? "#000000"}
                            onInput={(e) => setSwatch(vi, e.currentTarget.value)}
                            class="h-control w-10 shrink-0 cursor-pointer rounded-md border border-input bg-control p-0.5 hover:border-input-hover"
                          />
                          <TextField
                            class="w-24"
                            hideLabel
                            label={`${heading()}: ${t("editor.swatch")} ${vi + 1}`}
                            value={val().swatch ?? ""}
                            onChange={(v) => setSwatch(vi, v)}
                            placeholder="#rrggbb"
                            inputClass="figures"
                            maxLength={7}
                            error={
                              (val().swatch ?? "").trim() !== "" &&
                              !hexOf(val().swatch ?? "") &&
                              t("editor.invalidSwatch")
                            }
                          />
                        </div>
                      </Cell>
                    </Show>
                    <td class="flex justify-end @xl:table-cell @xl:w-12 @xl:px-3 @xl:text-right">
                      <Button
                        category="tertiary"
                        size="small"
                        iconOnly
                        icon="remove"
                        aria-label={`${t("common.remove")}: ${label(val().name_i18n) || vi + 1}`}
                        disabled={props.option.values.length <= 1}
                        onClick={() =>
                          props.onChange({
                            ...props.option,
                            values: props.option.values.filter((_, j) => j !== vi),
                          })
                        }
                      />
                    </td>
                  </tr>
                )}
              </Index>
            </tbody>
          </table>
        </div>
        <div class="flex flex-wrap items-center gap-2">
          <Button icon="plus" onClick={addValue} disabled={props.option.values.length >= 100}>
            {t("editor.addValue")}
          </Button>
          <Button category="tertiary" variant="danger" onClick={props.onRemove}>
            {t("editor.removeOption")}
          </Button>
        </div>
        <Checkbox label={t("editor.coloured")} checked={coloured()} onChange={showColours} />
      </fieldset>
    </Collapse>
  );
}

export interface Holdings {
  prices: string[];
  stock: number;
}

export function holdingsText(h: Holdings): string {
  const parts = [...h.prices, ...(h.stock ? [plural("inventory.pieces", h.stock)] : [])];
  return parts.join(", ") || t("editor.holdsNothing");
}

export const eanWrong = (v: Pick<VariantDraft, "ean">) =>
  v.ean.trim() !== "" && !eanValid(v.ean.trim());

export interface VariantFieldsProps {
  variant: VariantDraft;
  name: string;
  sku: string | undefined;
  onChange: (patch: Partial<VariantDraft>) => void;
  onDefault: () => void;
}

const SkuField = (props: VariantFieldsProps) => (
  <TextField
    hideLabel
    label={`${t("editor.sku")}: ${props.name}`}
    value={props.variant.sku}
    onChange={(sku) => props.onChange({ sku })}
    placeholder={props.sku}
    inputClass="figures"
    maxLength={64}
  />
);

const EanField = (props: VariantFieldsProps) => (
  <TextField
    hideLabel
    label={`${t("editor.ean")}: ${props.name}`}
    value={props.variant.ean}
    onChange={(ean) => props.onChange({ ean })}
    inputMode="numeric"
    inputClass="figures"
    maxLength={14}
    error={eanWrong(props.variant) && t("editor.invalidEan")}
  />
);

const WeightField = (props: VariantFieldsProps) => (
  <TextField
    hideLabel
    label={`${t("editor.weight")}: ${props.name}`}
    value={props.variant.weight_g}
    onChange={(weight_g) => props.onChange({ weight_g })}
    inputMode="numeric"
    inputClass="figures text-right"
  />
);

const DefaultField = (props: VariantFieldsProps) => (
  <input
    type="radio"
    name="default-variant"
    class={`block ${radioClass}`}
    aria-label={`${t("editor.isDefault")}: ${props.name}`}
    checked={props.variant.is_default}
    onChange={() => props.onDefault()}
  />
);

export function VariantDetails(props: VariantFieldsProps & { onRemove: () => void }) {
  const row = (name: string, field: JSX.Element) => (
    <div class="flex items-center gap-3">
      <span aria-hidden="true" class="w-20 shrink-0 text-sm text-muted-foreground">
        {name}
      </span>
      <div class="min-w-0 flex-1">{field}</div>
    </div>
  );
  return (
    <div class="grid gap-2">
      {row(t("editor.sku"), <SkuField {...props} />)}
      {row(t("editor.ean"), <EanField {...props} />)}
      {row(t("editor.weight"), <WeightField {...props} />)}
      {row(t("editor.isDefault"), <DefaultField {...props} />)}
      <div>
        <Button size="small" icon="remove" onClick={() => props.onRemove()}>
          {t("editor.removeVariant")}
          <span class="sr-only">: {props.name}</span>
        </Button>
      </div>
    </div>
  );
}

/** Options (with translated names and values) and the variant matrix (SKU, EAN, weight). */
export function VariantsEditor(props: {
  options: OptionDraft[];
  variants: VariantDraft[];
  invalid: boolean;
  /** The SKUs the variants are saved with, by key. */
  skus: Map<string, string>;
  name: (v: VariantDraft) => string;
  /** Undefined while prices or stock are loading. */
  holdings: (key: string) => Holdings | undefined;
  /** The typed prices of a variant that the next save stores, in words. */
  afterSaving: (key: string) => string;
  savedElsewhere: boolean;
  onOptions: (o: OptionDraft[]) => void;
  onVariants: (v: VariantDraft[]) => void;
}) {
  const [heir, setHeir] = createSignal<number>();
  const [opened, setOpened] = createSignal<ReadonlySet<string>>(new Set());
  const toggle = (key: string) => {
    const next = new Set(opened());
    if (!next.delete(key)) next.add(key);
    setOpened(next);
  };
  const next = createMemo((): { variants: VariantDraft[]; error?: string } => {
    try {
      return { variants: variantMatrix(props.options, props.variants, heir()) };
    } catch (err) {
      return { variants: [], error: errorMessage(err) };
    }
  });
  const outOfStep = () =>
    props.variants.length > 0 && !variantsMatchOptions(props.options, props.variants);
  const missing = () => !outOfStep() && next().variants.length > props.variants.length;
  const update = () => {
    const { variants } = next();
    setHeir(undefined);
    props.onVariants(variants);
  };

  const held = (v: VariantDraft) => {
    const h = props.holdings(v.key);
    return h && (h.prices.length > 0 || h.stock !== 0) ? h : undefined;
  };
  const nextName = (v: VariantDraft | undefined) => (v && variantLabel(props.options, v)) ?? "…";
  /** The question the options leave open: where the only variant goes, or which one stays. */
  const choice = () => {
    const { variants } = next();
    const stored = props.variants.filter((v) => !isNew(v.key));
    const [only] = stored;
    const h = only && Object.keys(only.values).length === 0 && held(only);
    if (props.options.length > 0 && h) {
      const values = {
        name: nextName(variants.find((v) => v.key === only.key)),
        stock: plural("inventory.pieces", h.stock),
      };
      const text = h.prices.length === 0 ? "stockMoves" : h.stock === 0 ? "priceMoves" : "bothMove";
      return {
        text: t(`editor.${text}`, values),
        label: t("editor.moveTo"),
        value: variants.findIndex((v) => v.key === only.key),
        options: variants.map((v, i) => ({ value: String(i), label: nextName(v) })),
      };
    }
    if (props.options.length > 0 || stored.length < 2) return undefined;
    return {
      text: t("editor.oneStays"),
      label: t("editor.stays"),
      value: props.variants.findIndex((v) => v.key === variants[0]?.key),
      options: stored.map((v) => ({
        value: String(props.variants.indexOf(v)),
        label: props.name(v),
      })),
    };
  };
  const moves = () => {
    const named = props.variants.flatMap((before) => {
      const after = next().variants.find((v) => v.key === before.key);
      const names = [props.name(before), nextName(after)];
      return after && held(before) && names[0] !== names[1] ? [names.join(" → ")] : [];
    });
    return named.slice(0, 4).join(", ") + (named.length > 4 ? ", …" : "");
  };

  const unsaved = (v: VariantDraft) => isNew(v.key) || Object.values(v.values).some(isNew);
  const mixed = () => props.variants.some(unsaved) && props.variants.some((v) => !isNew(v.key));
  const shown = (v: VariantDraft) => !props.savedElsewhere || isNew(v.key);
  const setVariant = (i: number, patch: Partial<VariantDraft>) =>
    props.onVariants(props.variants.map((v, j) => (j === i ? { ...v, ...patch } : v)));

  return (
    <div class="flex flex-col gap-4">
      <p class="text-sm text-muted-foreground">
        {props.options.length > 0 ? t("editor.matrixHint") : t("editor.optionsHint")}
      </p>
      <Index each={props.options}>
        {(o, i) => (
          <OptionEditor
            option={o()}
            index={i}
            invalid={props.invalid}
            onChange={(next) => props.onOptions(props.options.map((x, j) => (j === i ? next : x)))}
            onRemove={() => props.onOptions(props.options.filter((_, j) => j !== i))}
          />
        )}
      </Index>
      <Show when={next().error}>{(message) => <Alert tone="error">{message()}</Alert>}</Show>
      <Show when={outOfStep() && !next().error}>
        <Alert tone={choice() ? "info" : "warning"} live>
          <div class="flex flex-col items-start gap-3">
            <Show
              when={choice()}
              fallback={
                <p>
                  {t("editor.outOfStep")} {moves() && t("editor.moves", { moves: moves() })}
                </p>
              }
            >
              {(c) => (
                <>
                  <p>{c().text}</p>
                  <Show when={c().options.length > 1}>
                    <SelectField
                      class="w-60 max-w-full"
                      label={c().label}
                      value={String(c().value)}
                      options={c().options}
                      onChange={(i) => setHeir(Number(i))}
                    />
                  </Show>
                </>
              )}
            </Show>
            <Button icon="retry" onClick={update}>
              {t("editor.regenerate")}
            </Button>
          </div>
        </Alert>
      </Show>
      <div class="flex flex-wrap gap-2">
        <Button
          icon="plus"
          disabled={props.options.length >= 5}
          onClick={() =>
            props.onOptions([
              ...props.options,
              { key: newKey(), name_i18n: {}, values: [{ key: newKey(), name_i18n: {} }] },
            ])
          }
        >
          {t("editor.addOption")}
        </Button>
        <Show when={missing()}>
          <Button icon="retry" onClick={update}>
            {t(props.options.length > 0 ? "editor.regenerate" : "editor.singleVariant")}
          </Button>
        </Show>
      </div>
      <Show
        when={props.variants.length > 0}
        fallback={<p class="text-sm text-muted-foreground">{t("editor.noVariants")}</p>}
      >
        <Show when={props.savedElsewhere}>
          <p class="text-sm text-muted-foreground">{t("editor.variantsInPrices")}</p>
        </Show>
        <div
          class="rounded-md border border-border"
          classList={{ hidden: !props.variants.some(shown) }}
        >
          <table class={stackedTable}>
            <caption class="sr-only">{t("editor.variants")}</caption>
            <thead class={headClass}>
              <tr>
                <Th>{t("editor.variant")}</Th>
                <Th>{t("editor.sku")}</Th>
                <Th>{t("editor.ean")}</Th>
                <Th class="text-right">{t("editor.weight")}</Th>
                <Th>{t("editor.isDefault")}</Th>
                <Th srOnly>{t("common.actions")}</Th>
              </tr>
            </thead>
            <tbody class={bodyClass}>
              <Index each={props.variants}>
                {(v, i) => {
                  const name = () => props.name(v());
                  const open = () => props.invalid || eanWrong(v()) || opened().has(v().key);
                  const fields: VariantFieldsProps = {
                    get variant() {
                      return v();
                    },
                    get name() {
                      return name();
                    },
                    get sku() {
                      return props.skus.get(v().key);
                    },
                    onChange: (patch) => setVariant(i, patch),
                    onDefault: () =>
                      props.onVariants(
                        props.variants.map((x, j) => ({ ...x, is_default: j === i })),
                      ),
                  };
                  const has = () => {
                    if (isNew(v().key)) return t("editor.newVariant");
                    const h = props.holdings(v().key);
                    return h && holdingsText(h);
                  };
                  const about = () => (
                    <span class="block text-xs font-normal text-muted-foreground">
                      {has()}
                      <Show when={props.afterSaving(v().key)}>
                        {(prices) => (
                          <span class="block">{t("editor.afterSaving", { prices: prices() })}</span>
                        )}
                      </Show>
                    </span>
                  );
                  return (
                    <Show when={shown(v())}>
                      <tr class={rowClass}>
                        <th
                          scope="row"
                          class="block pr-10 pb-1 text-left font-semibold text-heading @xl:table-cell @xl:px-3 @xl:py-2"
                        >
                          <button
                            type="button"
                            class="flex w-full items-start gap-1.5 rounded-sm text-left @xl:hidden"
                            aria-expanded={open()}
                            onClick={() => toggle(v().key)}
                          >
                            <Icon
                              name={open() ? "chevron-down" : "chevron-right"}
                              class="mt-0.5 shrink-0 text-muted-foreground"
                            />
                            <span class="min-w-0">
                              {name()}
                              {about()}
                            </span>
                          </button>
                          <span class="hidden @xl:block">
                            {name()}
                            <Show when={mixed()}>{about()}</Show>
                          </span>
                        </th>
                        <Cell name={t("editor.sku")} folded={!open()}>
                          <SkuField {...fields} />
                        </Cell>
                        <Cell name={t("editor.ean")} folded={!open()}>
                          <EanField {...fields} />
                        </Cell>
                        <Cell name={t("editor.weight")} class="@xl:w-32" folded={!open()}>
                          <WeightField {...fields} />
                        </Cell>
                        <Cell name={t("editor.isDefault")} folded={!open()}>
                          <DefaultField {...fields} />
                        </Cell>
                        <td class="absolute top-2 right-2 @xl:static @xl:table-cell @xl:w-12 @xl:px-3 @xl:text-right">
                          <Button
                            category="tertiary"
                            size="small"
                            iconOnly
                            icon="remove"
                            aria-label={`${t("common.remove")}: ${name()}`}
                            onClick={() =>
                              props.onVariants(props.variants.filter((_, j) => j !== i))
                            }
                          />
                        </td>
                      </tr>
                    </Show>
                  );
                }}
              </Index>
            </tbody>
          </table>
        </div>
      </Show>
    </div>
  );
}
