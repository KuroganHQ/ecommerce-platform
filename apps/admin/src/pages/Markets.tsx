import {
  Alert,
  Badge,
  Button,
  Card,
  Checkbox,
  Dialog,
  EmptyState,
  hintClass,
  labelClass,
  linkClass,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Index, Show } from "solid-js";
import {
  PageHeader,
  QueryState,
  showSection,
  Th,
  tableClass,
  tdClass,
} from "../components/Page.tsx";
import { ErrorText } from "../components/Plan.tsx";
import { RowButton } from "../components/Row.tsx";
import { LOCALES, languageInText, languageName, locale, t } from "../i18n/index.ts";
import { api, idempotencyKey, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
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
  returns_days: "",
  returns_free: false,
});

const changed = <T,>(now: T, before: T) =>
  JSON.stringify(now) === JSON.stringify(before) ? undefined : now;
const returnsOf = (f: ReturnType<typeof blank>): Market["returns"] | undefined => {
  const typed = f.returns_days.trim();
  if (!typed) return { days: null, free: false };
  const days = Number(typed);
  return /^\d{2,3}$/.test(typed) && days >= 14 && days <= 365
    ? { days, free: f.returns_free }
    : undefined;
};
const returnsText = (m: Market) => {
  const { days, free } = m.returns;
  if (!days) return t("markets.returnsLaw");
  return t(free ? "markets.returnsFreeWithin" : "markets.returnsWithin", { days });
};
const nameId = (id: string) => `market-${id}`;
const countries = (m: Market) => m.country_codes.map(countryName).join(", ");
const languages = (m: Market) =>
  new Intl.ListFormat(locale(), { type: "conjunction" }).format(m.locales.map(languageInText));
const MainLanguage = (props: { market: Market }) => (
  <Show when={props.market.locales.length > 1}>
    <p class="text-xs text-muted-foreground">
      {t("markets.mainLanguage", { language: languageInText(props.market.default_locale) })}
    </p>
  </Show>
);

export default function Markets() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const markets = useMarkets();
  const [open, setOpen] = createSignal(false);
  const [form, setForm] = createSignal(blank());
  const [error, setError] = createSignal<unknown>();
  const [returnsWrong, setReturnsWrong] = createSignal(false);
  const [shown, setShown] = createSignal<Market>();
  const [editId, setEditId] = createSignal<string>();
  const [opened, setOpened] = createSignal(blank());
  const edited = () => markets.data?.items.find((m) => m.id === editId());
  const locked = () => edited()?.has_orders === true;
  const choices = () => [...new Set([...LANGUAGES, ...(edited()?.locales ?? [])])];
  const removesLanguage = () => edited()?.locales.some((l) => !form().locales.includes(l));
  const bankAccounts = createQuery(() => ({
    queryKey: tenantKey("bank-accounts"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/bank-accounts", { params: { header: tenantHeader() } })),
    enabled: !!editId() && !locked(),
  }));
  const movesBankAccount = () =>
    form().currency !== edited()?.currency &&
    bankAccounts.data?.items.some((a) => a.active && a.market_id === editId());
  const set = (patch: Partial<ReturnType<typeof blank>>) => setForm({ ...form(), ...patch });

  const code = () => form().code.trim().toLowerCase() || (form().countries[0] ?? "").toLowerCase();
  const setLanguage = (l: string, on: boolean) => {
    const locales = choices().filter((x) => (x === l ? on : form().locales.includes(x)));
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
      void qc.invalidateQueries({ queryKey: tenantKey("price-lists") });
      await qc.invalidateQueries({ queryKey: tenantKey("markets") });
      showToast({ title: t("common.created"), closeLabel: t("common.close") });
    },
    onError: (err) => setError(() => err),
  }));

  const focusRow = (id: string) => setTimeout(() => showSection(nameId(id)));
  const update = createMutation(() => ({
    mutationFn: (id: string) => {
      const f = form();
      const o = opened();
      return unwrap(
        api.PATCH("/admin/v1/markets/{id}", {
          params: { header: tenantHeader(), path: { id } },
          body: {
            name: changed(f.name.trim(), o.name),
            default_locale: changed(f.default_locale, o.default_locale),
            locales: changed(f.locales, o.locales),
            country_codes: locked() ? undefined : changed(f.countries, o.countries),
            currency: locked() ? undefined : changed(f.currency, o.currency),
            returns: changed(returnsOf(f), returnsOf(o)),
          },
        }),
      );
    },
    onSuccess: async (m) => {
      void qc.invalidateQueries({ queryKey: tenantKey("bank-accounts") });
      void qc.invalidateQueries({ queryKey: tenantKey("bank-account", m.id) });
      void qc.invalidateQueries({ queryKey: tenantKey("price-lists") });
      await qc.invalidateQueries({ queryKey: tenantKey("markets") });
      setOpen(false);
      focusRow(m.id);
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    },
    onError: (err) => {
      setError(() => err);
      return qc.invalidateQueries({ queryKey: tenantKey("markets") });
    },
  }));
  const openEdit = (m: Market) => {
    setShown(undefined);
    setEditId(m.id);
    setOpened({
      ...blank(),
      name: m.name,
      countries: m.country_codes,
      currency: m.currency,
      default_locale: m.default_locale,
      locales: m.locales,
      returns_days: String(m.returns.days ?? ""),
      returns_free: m.returns.free,
    });
    setForm(opened());
    setReturnsWrong(false);
    setError(undefined);
    setOpen(true);
  };
  let returnsField: HTMLInputElement | undefined;
  const saving = () => create.isPending || update.isPending;
  const changeOpen = (o: boolean) => {
    if (saving()) return;
    const id = editId();
    setOpen(o);
    if (!o && id) focusRow(id);
  };

  const wide = "hidden @2xl:table-cell";
  const newButton = () => (
    <Button
      icon="plus"
      variant="confirm"
      disabled={!can("admin")}
      onClick={() => {
        setEditId(undefined);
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
                      <tr class="relative hover:bg-subtle">
                        <td class={tdClass}>
                          <span class="flex flex-wrap items-center gap-2">
                            <RowButton onClick={() => setShown(m)}>
                              <span id={nameId(m.id)}>{m.name}</span>
                            </RowButton>
                            <Show when={m.is_default}>
                              <Badge tone="info">{t("markets.defaultBadge")}</Badge>
                            </Show>
                          </span>
                          <p class="text-xs text-muted-foreground @2xl:hidden">
                            {t("markets.sellsTo")}: {countries(m)}
                          </p>
                          <div class="text-xs text-muted-foreground @2xl:hidden">
                            <p>
                              {t("markets.locales")}: {languages(m)}
                            </p>
                            <MainLanguage market={m} />
                            <p>{t(`markets.prices_${m.tax_mode}`)}</p>
                          </div>
                        </td>
                        <td class={`${tdClass} ${wide}`}>{countries(m)}</td>
                        <td class={`${tdClass} ${wide}`}>
                          {languages(m)}
                          <MainLanguage market={m} />
                        </td>
                        <td class={tdClass}>{m.currency}</td>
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

      <Dialog
        open={shown() !== undefined}
        onOpenChange={(o) => !o && setShown(undefined)}
        title={shown()?.name ?? ""}
        closeLabel={t("common.close")}
        footer={
          <Show when={can("admin") && shown()}>
            {(m) => (
              <Button variant="confirm" onClick={() => openEdit(m())}>
                {t("common.edit")}
              </Button>
            )}
          </Show>
        }
      >
        <Show when={shown()}>
          {(m) => (
            <div class="flex flex-col gap-4 text-sm">
              <dl class="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-2 [&_dt]:text-muted-foreground">
                <dt>{t("markets.sellsTo")}</dt>
                <dd>{countries(m())}</dd>
                <dt>{t("markets.locales")}</dt>
                <dd>{languages(m())}</dd>
                <dt>{t("markets.defaultLocale")}</dt>
                <dd>{languageInText(m().default_locale)}</dd>
                <dt>{t("markets.currency")}</dt>
                <dd>{m().currency}</dd>
                <dt>{t("markets.taxMode")}</dt>
                <dd>{t(`markets.${m().tax_mode}`)}</dd>
                <dt>{t("markets.returns")}</dt>
                <dd>{returnsText(m())}</dd>
                <dt>{t("markets.code")}</dt>
                <dd class="font-mono text-xs leading-5">{m().code}</dd>
              </dl>
              <p class="flex flex-wrap gap-x-4 gap-y-1">
                {t("markets.changeIn")}:
                <A class={linkClass} href={`/settings/payments?market=${m().id}`}>
                  {t("payments.title")}
                </A>
                <A class={linkClass} href={`/settings/shipping?market=${m().id}`}>
                  {t("nav.shippingMethods")}
                </A>
              </p>
            </div>
          )}
        </Show>
      </Dialog>

      <Dialog
        open={open()}
        onOpenChange={changeOpen}
        title={editId() ? t("markets.edit", { name: edited()?.name ?? "" }) : t("markets.new")}
      >
        <form
          class="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            const id = editId();
            setReturnsWrong(!returnsOf(form()));
            if (returnsWrong()) returnsField?.focus();
            else if (id) update.mutate(id);
            else create.mutate();
          }}
        >
          <fieldset disabled={saving()} class="flex min-w-0 flex-col gap-4">
            <TextField
              label={t("markets.name")}
              description={t("markets.nameHint")}
              value={form().name}
              onChange={(name) => set({ name })}
              required
              maxLength={200}
            />
            <Show
              when={!locked()}
              fallback={
                <Alert tone="info" title={t("markets.locked")}>
                  <p>
                    {t("markets.sellsTo")}: {edited()?.country_codes.map(countryName).join(", ")}
                  </p>
                  <p>
                    {t("markets.currency")}: {edited()?.currency}
                  </p>
                </Alert>
              }
            >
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
                          onClick={() =>
                            set({ countries: form().countries.filter((_, j) => j !== i) })
                          }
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
                description={editId() && t("markets.currencyHint")}
              />
              <p role="status" class={`${hintClass} empty:hidden`}>
                {movesBankAccount() ? t("markets.checkBankAccount") : ""}
              </p>
            </Show>
            <fieldset class="flex flex-col gap-2">
              <legend class={`${labelClass} mb-2`}>{t("markets.locales")}</legend>
              <div class="flex flex-wrap gap-4">
                <For each={choices()}>
                  {(l) => (
                    <Checkbox
                      label={languageName(l)}
                      checked={form().locales.includes(l)}
                      onChange={(on) => setLanguage(l, on)}
                    />
                  )}
                </For>
              </div>
              <p role="status" class={`${hintClass} empty:hidden`}>
                {removesLanguage() ? t("markets.languageRemoved") : ""}
              </p>
            </fieldset>
            <Show when={form().locales.length > 1}>
              <SelectField
                label={t("markets.defaultLocale")}
                value={form().default_locale}
                options={form().locales.map((l) => ({ value: l, label: languageName(l) }))}
                onChange={(default_locale) => set({ default_locale })}
              />
            </Show>
            <Show when={editId()}>
              <TextField
                ref={(el) => {
                  returnsField = el;
                }}
                label={t("markets.returnsDays")}
                description={t("markets.returnsHint")}
                error={returnsWrong() && t("errors.invalid_returns")}
                value={form().returns_days}
                inputMode="numeric"
                maxLength={3}
                onChange={(returns_days) => set({ returns_days })}
              />
              <Checkbox
                label={t("markets.returnsFree")}
                checked={form().returns_days.trim() !== "" && form().returns_free}
                disabled={form().returns_days.trim() === ""}
                onChange={(returns_free) => set({ returns_free })}
              />
            </Show>
            <Show when={!editId()}>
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
            </Show>
          </fieldset>
          <Show when={error()}>
            <Alert tone="error">
              <ErrorText error={error()} />
            </Alert>
          </Show>
          <div class="flex justify-end gap-2">
            <Button disabled={saving()} onClick={() => changeOpen(false)}>
              {t("common.cancel")}
            </Button>
            <Button
              type="submit"
              variant="confirm"
              loading={saving()}
              disabled={!form().locales.length}
            >
              {t(editId() ? "common.save" : "common.create")}
            </Button>
          </div>
        </form>
      </Dialog>
    </>
  );
}
