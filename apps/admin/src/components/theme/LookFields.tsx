import { Collapse, SelectField, TextField } from "@platform/ui";
import { createMemo, createSignal, For, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import {
  type ColorSection,
  colorSections,
  fontName,
  hexOf,
  isColorKey,
  type TokenGroups,
} from "../../lib/themes.ts";

const FONT_USES = ["display", "sans"] as const;
const RADII = ["sm", "md", "lg", "xl"] as const;

const colorName = (key: string) => (isColorKey(key) ? t(`themes.colorNames.${key}`) : key);
const fontUse = (key: string) => {
  const known = FONT_USES.find((k) => k === key);
  return known ? t(`themes.fontNames.${known}`) : key;
};
const radiusName = (key: string) => {
  const known = RADII.find((k) => k === key);
  return known ? t(`themes.radiusNames.${known}`) : key;
};
const sizes: readonly string[] = RADII;
const bySize = (a: string, b: string) => sizes.indexOf(a) - sizes.indexOf(b);

/** The name of `group.key` outside its section: the footer has a text and a background too. */
export function valueName(value: string): string {
  const [group, key = ""] = value.split(".");
  if (group === "fonts") return `${t("themes.typography")}: ${fontUse(key)}`;
  if (group === "radius") return `${t("themes.radius")}: ${radiusName(key)}`;
  if (key === "buy-label") return t("look.buyLabel");
  return key.startsWith("panel") && isColorKey(key)
    ? `${t("themes.sections.footer")}: ${colorName(key)}`
    : colorName(key);
}

const legendClass = "mb-3 text-base font-semibold text-heading";

export function LookFields(props: {
  shown: TokenGroups;
  fonts: readonly string[];
  problems: Record<string, string>;
  unused: readonly string[];
  locked: boolean;
  onChange: (value: string, to: string) => void;
}) {
  const [unfolded, setUnfolded] = createSignal<Partial<Record<ColorSection, boolean>>>({});
  const sameKeys = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
  const sections = createMemo(() => colorSections(props.shown.colors), undefined, {
    equals: sameKeys,
  });
  const fontKeys = createMemo(() => Object.keys(props.shown.fonts), undefined, {
    equals: sameKeys,
  });
  const radiusKeys = createMemo(() => Object.keys(props.shown.radius).sort(bySize), undefined, {
    equals: sameKeys,
  });
  const hint = (value: string) =>
    props.unused.includes(value) ? t("look.unusedValue") : undefined;
  const stackName = (stack: string) =>
    stack.startsWith("system-ui") ? t("themes.deviceFont") : fontName(stack);
  const colors = (keys: readonly string[]) => (
    <div class="grid gap-4 @xl:grid-cols-2">
      <For each={keys}>
        {(k) => (
          <div class="flex gap-2">
            <input
              type="color"
              aria-label={t("themes.pick", { name: colorName(k) })}
              value={hexOf(props.shown.colors[k] ?? "") ?? "#000000"}
              disabled={props.locked}
              onInput={(e) => props.onChange(`colors.${k}`, e.currentTarget.value)}
              class="mt-7 h-control w-10 shrink-0 cursor-pointer rounded-md border border-input bg-control p-0.5 hover:border-input-hover disabled:cursor-not-allowed"
            />
            <TextField
              class="min-w-0 grow"
              label={colorName(k)}
              value={props.shown.colors[k] ?? ""}
              onChange={(v) => props.onChange(`colors.${k}`, v)}
              error={props.problems[`colors.${k}`]}
              description={hint(`colors.${k}`)}
              readOnly={props.locked}
              inputClass="figures"
            />
          </div>
        )}
      </For>
    </div>
  );
  return (
    <div class="flex flex-col gap-6">
      <div class="flex flex-col gap-3">
        <For each={sections()}>
          {(s) => (
            <Show
              when={s.section !== "main"}
              fallback={
                <fieldset class="min-w-0 pb-2">
                  <legend class={legendClass}>{t("themes.sections.main")}</legend>
                  {colors(s.keys)}
                </fieldset>
              }
            >
              <Collapse
                class="rounded-md border border-border px-3 py-1"
                open={unfolded()[s.section] || s.keys.some((k) => props.problems[`colors.${k}`])}
                onToggle={(open) => setUnfolded((u) => ({ ...u, [s.section]: open }))}
                summary={
                  <span class="flex min-w-0 flex-1 flex-wrap items-center justify-between gap-x-4 gap-y-1">
                    <span>{t(`themes.sections.${s.section}`)}</span>
                    <Swatches colors={s.keys.map((k) => props.shown.colors[k] ?? "")} />
                  </span>
                }
              >
                <fieldset class="-ml-5 min-w-0 pt-1 pb-3">
                  <legend class="sr-only">{t(`themes.sections.${s.section}`)}</legend>
                  {colors(s.keys)}
                </fieldset>
              </Collapse>
            </Show>
          )}
        </For>
      </div>
      <fieldset class="min-w-0">
        <legend class={legendClass}>{t("themes.typography")}</legend>
        <div class="grid gap-4 @xl:grid-cols-2">
          <For each={fontKeys()}>
            {(k) => (
              <SelectField
                label={fontUse(k)}
                value={props.shown.fonts[k] ?? ""}
                options={props.fonts.map((stack) => ({ value: stack, label: stackName(stack) }))}
                onChange={(v) => props.onChange(`fonts.${k}`, v)}
                description={hint(`fonts.${k}`)}
                disabled={props.locked}
              />
            )}
          </For>
        </div>
      </fieldset>
      <fieldset class="min-w-0">
        <legend class={legendClass}>{t("themes.radius")}</legend>
        <p class="-mt-2 mb-3 text-sm text-muted-foreground">{t("themes.radiusHint")}</p>
        <div class="grid gap-4 @xl:grid-cols-2">
          <For each={radiusKeys()}>
            {(k) => (
              <div class="flex gap-3">
                <span
                  aria-hidden="true"
                  class="mt-7 size-control shrink-0 border-t-2 border-l-2 border-border-strong bg-subtle"
                  style={{ "border-top-left-radius": props.shown.radius[k] }}
                />
                <TextField
                  class="min-w-0 grow"
                  label={radiusName(k)}
                  value={props.shown.radius[k] ?? ""}
                  onChange={(v) => props.onChange(`radius.${k}`, v)}
                  error={props.problems[`radius.${k}`]}
                  description={hint(`radius.${k}`)}
                  readOnly={props.locked}
                  inputClass="figures"
                />
              </div>
            )}
          </For>
        </div>
      </fieldset>
    </div>
  );
}

export function Swatches(props: { colors: readonly string[] }) {
  return (
    <span class="flex gap-1" aria-hidden="true">
      <For each={props.colors}>
        {(color) => (
          <span
            class="size-4 rounded-full border border-border"
            style={{ "background-color": color }}
          />
        )}
      </For>
    </span>
  );
}
