import { Alert, Button, Checkbox, Collapse, radioClass, TextField } from "@platform/ui";
import { createSignal, For, Index, type JSX, Show } from "solid-js";
import { contentLocales, errorMessage, t } from "../i18n/index.ts";
import {
  CONTENT_LOCALES,
  codify,
  compactI18n,
  eanValid,
  type ProductOption,
  settleOptions,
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

/** Code for a new option/value: from its first name, unique among `taken`. */
function freshCode(names: Record<string, string>, taken: readonly string[], fallback: string) {
  const base = codify(label(names)) || fallback;
  let code = base;
  for (let i = 2; taken.includes(code); i++) code = `${base}-${i}`;
  return code;
}

/** A field in a table cell; on a narrow page the row is a small form and the column name shows. */
function Cell(props: { name: string; class?: string; children: JSX.Element }) {
  return (
    <td
      class={`flex items-center gap-3 py-1 @xl:table-cell @xl:px-3 @xl:py-1 ${props.class ?? ""}`}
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
  option: ProductOption;
  index: number;
  locked: boolean;
  invalid: boolean;
  onChange: (o: ProductOption) => void;
  onRemove: () => void;
}) {
  const heading = () => label(props.option.name_i18n) || `#${props.index + 1}`;
  const isNew = Object.keys(compactI18n(props.option.name_i18n)).length === 0;
  const [open, setOpen] = createSignal(isNew);
  const [coloured, setColoured] = createSignal(props.option.values.some((v) => v.swatch));
  const setName = (l: string, v: string) => {
    const name_i18n = compactI18n({ ...props.option.name_i18n, [l]: v });
    props.onChange({
      ...props.option,
      name_i18n: { ...props.option.name_i18n, [l]: v },
      code: props.locked ? props.option.code : codify(label(name_i18n)) || props.option.code,
    });
  };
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
  const addValue = () => {
    const code = freshCode(
      {},
      props.option.values.map((v) => v.code),
      `v${props.option.values.length + 1}`,
    );
    props.onChange({ ...props.option, values: [...props.option.values, { code, name_i18n: {} }] });
  };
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
        <TextField
          class="max-w-60"
          label={t("editor.optionCode")}
          description={t("editor.optionCodeHint")}
          value={props.option.code}
          onChange={(v) => props.onChange({ ...props.option, code: v })}
          inputClass="figures"
          maxLength={64}
        />
      </fieldset>
    </Collapse>
  );
}

/** Options (with translated names and values) and the variant matrix (SKU, EAN, weight). */
export function VariantsEditor(props: {
  options: ProductOption[];
  variants: VariantDraft[];
  skuBase: string;
  /** A refused save complains about something here. */
  invalid: boolean;
  onOptions: (o: ProductOption[]) => void;
  onVariants: (v: VariantDraft[]) => void;
}) {
  const usedCodes = () => new Set(props.variants.flatMap((v) => Object.keys(v.option_values)));

  const optionLabel = (v: VariantDraft) =>
    props.options.length === 0
      ? t("editor.wholeProduct")
      : props.options
          .map((o) => {
            const val = o.values.find((x) => x.code === v.option_values[o.code]);
            return val ? label(val.name_i18n) || val.code : "?";
          })
          .join(" / ");

  const [matrixError, setMatrixError] = createSignal<string>();
  const outOfStep = () =>
    props.variants.length > 0 && !variantsMatchOptions(props.options, props.variants);

  const regenerate = () => {
    // Settle value codes from names first, so generated variants reference final codes.
    const options = settleOptions(props.options, (v, taken) =>
      /^v\d+(-\d+)?$/.test(v.code) && label(v.name_i18n)
        ? freshCode(v.name_i18n, taken, v.code)
        : v.code,
    );
    props.onOptions(options);
    try {
      props.onVariants(variantMatrix(options, props.variants, props.skuBase));
      setMatrixError(undefined);
    } catch (err) {
      setMatrixError(errorMessage(err));
    }
  };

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
            locked={usedCodes().has(o().code)}
            invalid={props.invalid}
            onChange={(next) => props.onOptions(props.options.map((x, j) => (j === i ? next : x)))}
            onRemove={() => props.onOptions(props.options.filter((_, j) => j !== i))}
          />
        )}
      </Index>
      <Show when={outOfStep()}>
        <Alert tone="warning" live>
          {t("editor.outOfStep")}
        </Alert>
      </Show>
      <Show when={matrixError()}>{(message) => <Alert tone="error">{message()}</Alert>}</Show>
      <div class="flex flex-wrap gap-2">
        <Button
          icon="plus"
          disabled={props.options.length >= 5}
          onClick={() =>
            props.onOptions([
              ...props.options,
              {
                code: freshCode(
                  {},
                  props.options.map((o) => o.code),
                  `option${props.options.length + 1}`,
                ),
                name_i18n: {},
                values: [{ code: "v1", name_i18n: {} }],
              },
            ])
          }
        >
          {t("editor.addOption")}
        </Button>
        <Show
          when={props.options.length > 0 || outOfStep()}
          fallback={
            <Show when={props.variants.length === 0}>
              <Button onClick={regenerate}>{t("editor.singleVariant")}</Button>
            </Show>
          }
        >
          <Button icon="retry" onClick={regenerate}>
            {t("editor.regenerate")}
          </Button>
        </Show>
      </div>
      <Show
        when={props.variants.length > 0}
        fallback={<p class="text-sm text-muted-foreground">{t("editor.noVariants")}</p>}
      >
        <div class="rounded-md border border-border">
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
                  const name = () => optionLabel(v());
                  const eanError = () => v().ean.trim() !== "" && !eanValid(v().ean.trim());
                  return (
                    <tr class={rowClass}>
                      <th
                        scope="row"
                        class="block pr-10 pb-1 text-left font-semibold text-heading @xl:table-cell @xl:px-3 @xl:py-2"
                      >
                        {name()}
                      </th>
                      <Cell name={t("editor.sku")}>
                        <TextField
                          hideLabel
                          label={`${t("editor.sku")}: ${name()}`}
                          value={v().sku}
                          onChange={(sku) => setVariant(i, { sku })}
                          inputClass="figures"
                          maxLength={64}
                          required
                        />
                      </Cell>
                      <Cell name={t("editor.ean")}>
                        <TextField
                          hideLabel
                          label={`${t("editor.ean")}: ${name()}`}
                          value={v().ean}
                          onChange={(ean) => setVariant(i, { ean })}
                          inputMode="numeric"
                          inputClass="figures"
                          maxLength={14}
                          error={eanError() && t("editor.invalidEan")}
                        />
                      </Cell>
                      <Cell name={t("editor.weight")} class="@xl:w-28">
                        <TextField
                          hideLabel
                          label={`${t("editor.weight")}: ${name()}`}
                          value={v().weight_g}
                          onChange={(weight_g) => setVariant(i, { weight_g })}
                          inputMode="numeric"
                          inputClass="figures text-right"
                        />
                      </Cell>
                      <Cell name={t("editor.isDefault")}>
                        <input
                          type="radio"
                          name="default-variant"
                          class={`block ${radioClass}`}
                          aria-label={`${t("editor.isDefault")}: ${name()}`}
                          checked={v().is_default}
                          onChange={() =>
                            props.onVariants(
                              props.variants.map((x, j) => ({ ...x, is_default: j === i })),
                            )
                          }
                        />
                      </Cell>
                      <td class="absolute top-2 right-2 @xl:static @xl:table-cell @xl:w-12 @xl:px-3 @xl:text-right">
                        <Button
                          category="tertiary"
                          size="small"
                          iconOnly
                          icon="remove"
                          aria-label={`${t("common.remove")}: ${name()}`}
                          onClick={() => props.onVariants(props.variants.filter((_, j) => j !== i))}
                        />
                      </td>
                    </tr>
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
