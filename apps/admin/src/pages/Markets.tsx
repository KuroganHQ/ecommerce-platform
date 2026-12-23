import {
  Alert,
  Badge,
  Button,
  Card,
  Checkbox,
  Dialog,
  EmptyState,
  labelClass,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Index, Show } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { errorMessage, LOCALES, languageInText, languageName, locale, t } from "../i18n/index.ts";
import { api, idempotencyKey, type Schemas, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { CURRENCIES } from "../lib/money.ts";
import { useMarkets } from "../lib/queries.ts";
import { countryName, EU_COUNTRIES } from "./TaxProfile.tsx";

type TaxMode = Schemas["TaxMode"];
type Market = Schemas["Market"];

const LANGUAGES: readonly string[] = LOCALES;

const blank = () => ({
  code: "",
  name: "",
  countries: ["CZ"],
  currency: "CZK",
  default_locale: "cs",
  locales: ["cs"],
  tax_mode: "gross" as TaxMode,
  is_default: false,
});

const countries = (m: Market) => m.country_codes.map(countryName).join(", ");
const languages = (m: Market) =>
  new Intl.ListFormat(locale(), { type: "conjunction" }).format(m.locales.map(languageInText));

export default function Markets() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const markets = useMarkets();
  const [open, setOpen] = createSignal(false);
  const [form, setForm] = createSignal(blank());
  const [error, setError] = createSignal<string>();
  const set = (patch: Partial<ReturnType<typeof blank>>) => setForm({ ...form(), ...patch });

  const code = () => form().code.trim().toLowerCase() || (form().countries[0] ?? "").toLowerCase();
  const setLanguage = (l: string, on: boolean) => {
    const locales = LANGUAGES.filter((x) => (x === l ? on : form().locales.includes(x)));
    const main = form().default_locale;
    set({ locales, default_locale: locales.includes(main) ? main : (locales[0] ?? "") });
  };

  const create = createMutation(() => ({
    mutationFn: () => {
      const f = form();
      return unwrap(
        api.POST("/admin/v1/markets", {
          params: { header: idempotencyKey() },
          body: {
            code: code(),
            name: f.name.trim(),
            country_codes: f.countries,
            currency: f.currency,
            default_locale: f.default_locale,
            locales: f.locales,
            tax_mode: f.tax_mode,
            is_default: f.is_default,
          },
        }),
      );
    },
    onSuccess: async () => {
      setOpen(false);
      await qc.invalidateQueries({ queryKey: tenantKey("markets") });
      showToast({ title: t("common.created"), closeLabel: t("common.close") });
    },
    onError: (err) => setError(errorMessage(err)),
  }));

  const wide = "hidden @2xl:table-cell";
  const newButton = () => (
    <Button
      variant="confirm"
      disabled={!can("admin")}
      onClick={() => {
        setForm(blank());
        setError(undefined);
        setOpen(true);
      }}
    >
      {t("markets.new")}
    </Button>
  );

  return (
    <>
      <PageHeader
        title={t("markets.title")}
        description={can("admin") ? t("markets.lead") : t("markets.adminOnly")}
        actions={newButton()}
      />
      <QueryState query={markets}>
        {(data) => (
          <Show
            when={data.items.length > 0}
            fallback={
              <EmptyState
                icon="earth"
                title={t("markets.emptyTitle")}
                description={t("markets.emptyDesc")}
              />
            }
          >
            <Card padding="none">
              <table class={tableClass}>
                <thead>
                  <tr>
                    <Th>{t("markets.market")}</Th>
                    <Th class={wide}>{t("markets.sellsTo")}</Th>
                    <Th class={wide}>{t("markets.locales")}</Th>
                    <Th>{t("markets.currency")}</Th>
                    <Th class={wide}>{t("markets.taxMode")}</Th>
                  </tr>
                </thead>
                <tbody>
                  <For each={data.items}>
                    {(m) => (
                      <tr>
                        <td class={tdClass}>
                          <span class="flex flex-wrap items-center gap-2">
                            <span class="font-semibold text-heading">{m.name}</span>
                            <Show when={m.is_default}>
                              <Badge tone="info">{t("markets.defaultBadge")}</Badge>
                            </Show>
                          </span>
                          <p class="text-xs text-muted-foreground @2xl:hidden">
                            {t("markets.sellsTo")}: {countries(m)}
                          </p>
                          <p class="text-xs text-muted-foreground @2xl:hidden">
                            {t("markets.locales")}: {languages(m)}
                          </p>
                        </td>
                        <td class={`${tdClass} ${wide}`}>{countries(m)}</td>
                        <td class={`${tdClass} ${wide}`}>
                          {languages(m)}
                          <Show when={m.locales.length > 1}>
                            <p class="text-xs text-muted-foreground">
                              {t("markets.mainLanguage", {
                                language: languageInText(m.default_locale),
                              })}
                            </p>
                          </Show>
                        </td>
                        <td class={tdClass}>
                          {m.currency}
                          <p class="text-xs text-muted-foreground @2xl:hidden">
                            {t(`markets.prices_${m.tax_mode}`)}
                          </p>
                        </td>
                        <td class={`${tdClass} ${wide}`}>{t(`markets.${m.tax_mode}`)}</td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </Card>
          </Show>
        )}
      </QueryState>

      <Dialog open={open()} onOpenChange={setOpen} title={t("markets.new")}>
        <form
          class="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            create.mutate();
          }}
        >
          <TextField
            label={t("markets.name")}
            description={t("markets.nameHint")}
            value={form().name}
            onChange={(name) => set({ name })}
            required
            maxLength={200}
          />
          <fieldset class="flex flex-col gap-2">
            <legend class={`${labelClass} mb-2`}>{t("markets.countries")}</legend>
            <Index each={form().countries}>
              {(country, i) => (
                <div class="flex items-center gap-2">
                  <SelectField
                    hideLabel
                    class="flex-1"
                    label={t("markets.country", { number: i + 1 })}
                    value={country()}
                    options={EU_COUNTRIES.map((c) => ({ value: c, label: countryName(c) }))}
                    onChange={(c) =>
                      set({ countries: form().countries.map((x, j) => (i === j ? c : x)) })
                    }
                  />
                  <Show when={form().countries.length > 1}>
                    <Button
                      category="tertiary"
                      iconOnly
                      icon="remove"
                      aria-label={`${t("common.remove")}: ${countryName(country())}`}
                      onClick={() => set({ countries: form().countries.filter((_, j) => j !== i) })}
                    />
                  </Show>
                </div>
              )}
            </Index>
            <Show when={EU_COUNTRIES.find((c) => !form().countries.includes(c))}>
              {(next) => (
                <Button
                  class="self-start"
                  category="tertiary"
                  icon="plus"
                  onClick={() => set({ countries: [...form().countries, next()] })}
                >
                  {t("markets.addCountry")}
                </Button>
              )}
            </Show>
          </fieldset>
          <SelectField
            label={t("markets.currency")}
            value={form().currency}
            options={CURRENCIES.map((c) => ({ value: c, label: c }))}
            onChange={(currency) => set({ currency })}
          />
          <fieldset class="flex flex-col gap-2">
            <legend class={`${labelClass} mb-2`}>{t("markets.locales")}</legend>
            <div class="flex flex-wrap gap-4">
              <For each={LANGUAGES}>
                {(l) => (
                  <Checkbox
                    label={languageName(l)}
                    checked={form().locales.includes(l)}
                    onChange={(on) => setLanguage(l, on)}
                  />
                )}
              </For>
            </div>
          </fieldset>
          <Show when={form().locales.length > 1}>
            <SelectField
              label={t("markets.defaultLocale")}
              value={form().default_locale}
              options={form().locales.map((l) => ({ value: l, label: languageName(l) }))}
              onChange={(default_locale) => set({ default_locale })}
            />
          </Show>
          <SelectField
            label={t("markets.taxMode")}
            value={form().tax_mode}
            options={[
              { value: "gross", label: t("markets.gross") },
              { value: "net", label: t("markets.net") },
            ]}
            onChange={(v) => set({ tax_mode: v as TaxMode })}
          />
          <TextField
            label={t("markets.code")}
            description={t("markets.codeHint")}
            value={form().code}
            placeholder={code()}
            onChange={(value) => set({ code: value })}
            maxLength={32}
          />
          <Checkbox
            label={t("markets.isDefault")}
            description={t("markets.isDefaultHint")}
            checked={form().is_default}
            onChange={(is_default) => set({ is_default })}
          />
          <Show when={error()}>
            <Alert tone="error">{error()}</Alert>
          </Show>
          <div class="flex justify-end gap-2">
            <Button onClick={() => setOpen(false)}>{t("common.cancel")}</Button>
            <Button
              type="submit"
              variant="confirm"
              loading={create.isPending}
              disabled={!form().locales.length}
            >
              {t("common.create")}
            </Button>
          </div>
        </form>
      </Dialog>
    </>
  );
}
