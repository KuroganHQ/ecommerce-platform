import { Alert, Button, Card, Collapse, SelectField, TextField } from "@platform/ui";
import { createMutation } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import {
  type ColorSection,
  colorSections,
  fontName,
  hexOf,
  isColorKey,
  type TokenGroups,
  tokenErrors,
  tokenGroups,
} from "../../lib/themes.ts";

const FONTS = [
  'Figtree, "Figtree Fallback", system-ui, sans-serif',
  "Arial, Helvetica, sans-serif",
  "Verdana, Geneva, sans-serif",
  'Georgia, "Times New Roman", serif',
  "system-ui, sans-serif",
];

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

const legendClass = "mb-3 text-base font-semibold text-heading";

export function ThemeColors(props: {
  tokens: unknown;
  base: string | undefined;
  tenant: string | null;
  onCreated: (version: Schemas["RevisionSummary"]) => Promise<void>;
  onError: (error: unknown) => void;
}) {
  const [draft, setDraft] = createSignal<TokenGroups>({ colors: {}, fonts: {}, radius: {} });
  const [dirty, setDirty] = createSignal(false);
  const [unfolded, setUnfolded] = createSignal<Partial<Record<ColorSection, boolean>>>({});
  let draftBase = props.base;
  let draftTenant = props.tenant;
  const followLiveTokensUnlessEdited = () => {
    const tokens = props.tokens;
    const tenant = props.tenant;
    const base = props.base;
    if (tenant !== draftTenant) {
      draftTenant = tenant;
      setDirty(false);
    }
    if (!dirty()) {
      draftBase = base;
      setDraft(tokenGroups(tokens));
    }
  };
  createEffect(followLiveTokensUnlessEdited);
  const conflict = () => dirty() && props.base !== draftBase;
  const errors = createMemo(() => tokenErrors(draft()));
  const sameSections = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
  const sections = createMemo(() => colorSections(draft().colors), undefined, {
    equals: sameSections,
  });
  const set = (group: keyof TokenGroups, key: string, value: string) => {
    setDirty(true);
    setDraft((d) => ({ ...d, [group]: { ...d[group], [key]: value } }));
  };
  const startOver = () => {
    setDirty(false);
    draftBase = props.base;
    setDraft(tokenGroups(props.tokens));
  };
  const save = createMutation(() => ({
    mutationFn: (tokens: TokenGroups) => {
      if (props.tenant !== draftTenant || conflict()) throw new Error(t("themes.draftConflict"));
      const body = { base_revision_id: draftBase ?? null, tokens };
      return unwrap(
        api.POST("/admin/v1/themes/revisions/tokens", { params: { header: tenantHeader() }, body }),
      );
    },
    onSuccess: (r, sent) => {
      if (draft() === sent) setDirty(false);
      return props.onCreated(r);
    },
    onError: props.onError,
  }));
  const message = (k: string) => {
    const e = errors()[k];
    return e ? t(`themes.invalid.${e}`) : undefined;
  };
  const colors = (keys: readonly string[]) => (
    <div class="grid gap-4 @xl:grid-cols-2 @4xl:grid-cols-3">
      <For each={keys}>
        {(k) => (
          <div class="flex gap-2">
            <input
              type="color"
              aria-label={t("themes.pick", { name: colorName(k) })}
              value={hexOf(draft().colors[k] ?? "") ?? "#000000"}
              onInput={(e) => set("colors", k, e.currentTarget.value)}
              class="mt-7 h-control w-10 shrink-0 cursor-pointer rounded-md border border-input bg-control p-0.5 hover:border-input-hover"
            />
            <TextField
              class="min-w-0 grow"
              label={colorName(k)}
              value={draft().colors[k] ?? ""}
              onChange={(v) => set("colors", k, v)}
              error={message(`colors.${k}`)}
              inputClass="figures"
            />
          </div>
        )}
      </For>
    </div>
  );
  return (
    <Card labelledBy="tokens-h" title={t("themes.tokens")} description={t("themes.tokensHint")}>
      <Show when={conflict()}>
        <Alert
          live
          tone="warning"
          class="mb-4"
          actions={
            <Button type="button" onClick={startOver}>
              {t("themes.loadLatestTokens")}
            </Button>
          }
        >
          {t("themes.draftConflict")}
        </Alert>
      </Show>
      <form
        class="flex flex-col gap-6"
        onSubmit={(e) => {
          e.preventDefault();
          if (dirty() && !conflict() && Object.keys(errors()).length === 0) save.mutate(draft());
        }}
      >
        <div class="flex flex-col gap-3">
          <For each={sections()}>
            {(s) => (
              <Show
                when={s.section !== "main"}
                fallback={
                  <fieldset class="pb-2">
                    <legend class={legendClass}>{t("themes.sections.main")}</legend>
                    {colors(s.keys)}
                  </fieldset>
                }
              >
                <Collapse
                  class="rounded-md border border-border px-3 py-1"
                  open={unfolded()[s.section] || s.keys.some((k) => errors()[`colors.${k}`])}
                  onToggle={(open) => setUnfolded((u) => ({ ...u, [s.section]: open }))}
                  summary={
                    <span class="flex min-w-0 flex-1 flex-wrap items-center justify-between gap-x-4 gap-y-1">
                      <span>{t(`themes.sections.${s.section}`)}</span>
                      <span class="flex gap-1" aria-hidden="true">
                        <For each={s.keys}>
                          {(k) => (
                            <span
                              class="size-4 rounded-full border border-border"
                              style={{ "background-color": draft().colors[k] }}
                            />
                          )}
                        </For>
                      </span>
                    </span>
                  }
                >
                  <fieldset class="-ml-5 pt-1 pb-3">
                    <legend class="sr-only">{t(`themes.sections.${s.section}`)}</legend>
                    {colors(s.keys)}
                  </fieldset>
                </Collapse>
              </Show>
            )}
          </For>
        </div>
        <fieldset>
          <legend class={legendClass}>{t("themes.typography")}</legend>
          <div class="grid gap-4 @xl:grid-cols-2">
            <For each={Object.keys(draft().fonts)}>
              {(k) => (
                <FontField
                  label={fontUse(k)}
                  value={draft().fonts[k] ?? ""}
                  onChange={(v) => set("fonts", k, v)}
                  error={message(`fonts.${k}`)}
                />
              )}
            </For>
          </div>
        </fieldset>
        <fieldset>
          <legend class={legendClass}>{t("themes.radius")}</legend>
          <p class="-mt-2 mb-3 text-sm text-muted-foreground">{t("themes.radiusHint")}</p>
          <div class="grid gap-4 @xl:grid-cols-2 @4xl:grid-cols-4">
            <For each={Object.keys(draft().radius).sort(bySize)}>
              {(k) => (
                <div class="flex gap-3">
                  <span
                    aria-hidden="true"
                    class="mt-7 size-control shrink-0 border-t-2 border-l-2 border-border-strong bg-subtle"
                    style={{ "border-top-left-radius": draft().radius[k] }}
                  />
                  <TextField
                    class="min-w-0 grow"
                    label={radiusName(k)}
                    value={draft().radius[k] ?? ""}
                    onChange={(v) => set("radius", k, v)}
                    error={message(`radius.${k}`)}
                    inputClass="figures"
                  />
                </div>
              )}
            </For>
          </div>
        </fieldset>
        <div class="flex flex-wrap gap-2 border-t border-border pt-4">
          <Button
            type="submit"
            variant="confirm"
            loading={save.isPending}
            disabled={!dirty() || conflict() || Object.keys(errors()).length > 0}
          >
            {t("themes.saveTokens")}
          </Button>
          <Show when={dirty() && !conflict()}>
            <Button category="tertiary" onClick={startOver}>
              {t("themes.discardTokens")}
            </Button>
          </Show>
        </div>
      </form>
    </Card>
  );
}

function FontField(props: {
  label: string;
  value: string;
  error: string | undefined;
  onChange: (value: string) => void;
}) {
  const [typing, setTyping] = createSignal(false);
  const name = (stack: string) =>
    stack.startsWith("system-ui") ? t("themes.deviceFont") : fontName(stack);
  const stacks = () => (FONTS.includes(props.value) ? FONTS : [props.value, ...FONTS]);
  return (
    <div class="flex flex-col gap-3">
      <SelectField
        label={props.label}
        value={typing() ? "" : props.value}
        options={[
          ...stacks().map((stack) => ({ value: stack, label: name(stack) })),
          { value: "", label: t("themes.otherFont") },
        ]}
        onChange={(v) => {
          setTyping(v === "");
          if (v) props.onChange(v);
        }}
      />
      <Show when={typing() || props.error}>
        <TextField
          label={t("themes.fontList")}
          value={props.value}
          onChange={props.onChange}
          error={props.error}
        />
      </Show>
    </div>
  );
}
