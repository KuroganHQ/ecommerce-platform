import {
  Alert,
  Button,
  Card,
  Checkbox,
  LoadingState,
  labelClass,
  Radio,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { SaveBar } from "../components/SaveBar.tsx";
import { errorMessage, formatDateTime, locale, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useHomeMarket } from "../lib/queries.ts";

type Profile = Schemas["TaxProfile"];
type Input = Schemas["TaxProfileInput"];
type Mode = Schemas["DistanceSalesMode"];
const DISTANCE_MODES: readonly Mode[] = ["destination", "origin_threshold"];

/** EU-27 (the platform sells within the EU). */
export const EU_COUNTRIES = [
  "AT",
  "BE",
  "BG",
  "CY",
  "CZ",
  "DE",
  "DK",
  "EE",
  "ES",
  "FI",
  "FR",
  "GR",
  "HR",
  "HU",
  "IE",
  "IT",
  "LT",
  "LU",
  "LV",
  "MT",
  "NL",
  "PL",
  "PT",
  "RO",
  "SE",
  "SI",
  "SK",
] as const;

export function countryName(code: string): string {
  try {
    return new Intl.DisplayNames([locale()], { type: "region" }).of(code) ?? code;
  } catch {
    return code;
  }
}

export const homeCountry = (home: Pick<Schemas["Market"], "code"> | undefined) =>
  EU_COUNTRIES.find((c) => c.toLowerCase() === home?.code);

const blank = (country = "CZ"): Input => ({
  vat_payer: true,
  establishment_country: country,
  vat_id: "",
  sk_ic_dph: "",
  distance_sales_mode: "destination",
  confirm_origin_threshold: false,
  cash_rounding_in_vat_base: false,
});

/** The tenant's VAT setup (spec A3); saving is a sensitive operation (A9 fresh auth). */
export default function TaxProfile() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const [form, setForm] = createSignal<Input>(blank());
  const [error, setError] = createSignal<string>();
  const set = (patch: Partial<Input>) => setForm({ ...form(), ...patch });

  const profile = createQuery(() => ({
    queryKey: tenantKey("tax-profile"),
    // `404` means "not configured yet": an empty form, not an error.
    queryFn: async (): Promise<Profile | null> => {
      try {
        return await unwrap(
          api.GET("/admin/v1/tax-profile", { params: { header: tenantHeader() } }),
        );
      } catch (err) {
        if (err instanceof ApiError && err.status === 404) return null;
        throw err;
      }
    },
  }));

  const home = useHomeMarket();

  // Fill the form once per shop/user: later refetches (e.g. the save response) must not
  // overwrite what the user is typing.
  const [loadedFor, setLoadedFor] = createSignal("");
  const formOf = () => JSON.stringify(tenantKey("tax-profile"));
  createEffect(() => {
    const p = profile.data;
    const key = formOf();
    if (p === undefined || loadedFor() === key || !home.settled()) return;
    setLoadedFor(key);
    setForm(
      p === null
        ? blank(homeCountry(home.market()))
        : {
            vat_payer: p.vat_payer,
            establishment_country: p.establishment_country,
            vat_id: p.vat_id ?? "",
            sk_ic_dph: p.sk_ic_dph ?? "",
            distance_sales_mode: p.distance_sales_mode,
            confirm_origin_threshold: Boolean(p.origin_threshold_confirmed_at),
            cash_rounding_in_vat_base: p.cash_rounding_in_vat_base,
          },
    );
  });

  const save = createMutation(() => ({
    // The cache key (user + shop) is fixed when the save starts, so a late answer can never be
    // stored under another shop or account.
    mutationFn: async () => {
      const key = tenantKey("tax-profile");
      const shipping = tenantKey("shipping-methods");
      const f = form();
      const profile = await unwrap(
        api.PUT("/admin/v1/tax-profile", {
          params: { header: tenantHeader() },
          body: {
            ...f,
            vat_id: f.vat_id?.trim() || null,
            // Only Slovak establishments have an IČ DPH (the API rejects it elsewhere).
            sk_ic_dph: f.establishment_country === "SK" ? f.sk_ic_dph?.trim() || null : null,
            confirm_origin_threshold:
              f.distance_sales_mode === "origin_threshold" && f.confirm_origin_threshold,
          },
        }),
      );
      return { profile, key, shipping };
    },
    onSuccess: ({ profile: p, key, shipping }) => {
      qc.setQueryData(key, p);
      void qc.invalidateQueries({ queryKey: shipping });
      if (JSON.stringify(key) !== JSON.stringify(tenantKey("tax-profile"))) return;
      setError(undefined);
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    },
    onError: (err) => setError(errorMessage(err)),
  }));

  const readOnly = () => !can("admin");

  return (
    <>
      <PageHeader title={t("nav.taxProfile")} description={t("taxProfile.lead")} />
      <QueryState query={profile}>
        {(p) => (
          <Show
            when={loadedFor() === formOf()}
            fallback={<LoadingState label={t("common.loading")} />}
          >
            <form
              class="flex max-w-2xl flex-col gap-6"
              onSubmit={(e) => {
                e.preventDefault();
                save.mutate();
              }}
            >
              <Show when={p === null}>
                <Alert tone="turn">{t("taxProfile.notSet")}</Alert>
              </Show>
              <Show when={readOnly()}>
                <Alert tone="info">{t("taxProfile.adminOnly")}</Alert>
              </Show>
              <Card aria-label={t("nav.taxProfile")}>
                <fieldset disabled={readOnly() || save.isPending} class="flex flex-col gap-5">
                  <Checkbox
                    label={t("taxProfile.vatPayer")}
                    checked={form().vat_payer}
                    disabled={readOnly()}
                    onChange={(vat_payer) => set({ vat_payer })}
                  />
                  <SelectField
                    label={t("taxProfile.establishment")}
                    value={form().establishment_country}
                    options={EU_COUNTRIES.map((c) => ({
                      value: c,
                      label: `${countryName(c)} (${c})`,
                    }))}
                    onChange={(establishment_country) => set({ establishment_country })}
                    disabled={readOnly()}
                  />
                  <div class="grid gap-5 sm:grid-cols-2">
                    <TextField
                      label={t("taxProfile.vatId")}
                      value={form().vat_id ?? ""}
                      onChange={(vat_id) => set({ vat_id })}
                      inputClass="figures"
                      maxLength={20}
                      disabled={readOnly()}
                    />
                    <Show when={form().establishment_country === "SK"}>
                      <TextField
                        label={t("taxProfile.skIcDph")}
                        value={form().sk_ic_dph ?? ""}
                        onChange={(sk_ic_dph) => set({ sk_ic_dph })}
                        inputClass="figures"
                        maxLength={20}
                        disabled={readOnly()}
                      />
                    </Show>
                  </div>
                  {/* Two exclusive options: radios, not a select. */}
                  <fieldset class="flex flex-col gap-2">
                    <legend class={`${labelClass} mb-2`}>{t("taxProfile.distanceMode")}</legend>
                    <For each={DISTANCE_MODES}>
                      {(mode) => (
                        <Radio
                          name="distance_sales_mode"
                          value={mode}
                          label={t(
                            mode === "destination" ? "taxProfile.destination" : "taxProfile.origin",
                          )}
                          description={
                            [
                              form().vat_payer && t(`taxProfile.example_${mode}`),
                              mode === "origin_threshold" && t("taxProfile.originHint"),
                            ]
                              .filter(Boolean)
                              .join(" ") || undefined
                          }
                          checked={form().distance_sales_mode === mode}
                          disabled={readOnly()}
                          onChange={() => set({ distance_sales_mode: mode })}
                        />
                      )}
                    </For>
                  </fieldset>
                  <Show when={form().distance_sales_mode === "origin_threshold"}>
                    <Checkbox
                      label={t("taxProfile.confirmOrigin")}
                      description={
                        p?.origin_threshold_confirmed_at
                          ? t("taxProfile.confirmedAt", {
                              at: formatDateTime(p.origin_threshold_confirmed_at),
                            })
                          : undefined
                      }
                      checked={form().confirm_origin_threshold ?? false}
                      disabled={readOnly()}
                      onChange={(confirm_origin_threshold) => set({ confirm_origin_threshold })}
                    />
                  </Show>
                  <Checkbox
                    label={t("taxProfile.cashRounding")}
                    checked={form().cash_rounding_in_vat_base ?? false}
                    disabled={readOnly()}
                    onChange={(cash_rounding_in_vat_base) => set({ cash_rounding_in_vat_base })}
                  />
                </fieldset>
              </Card>
              <Show when={error()}>
                <Alert tone="error">{error()}</Alert>
              </Show>
              <SaveBar>
                <Button
                  type="submit"
                  variant="confirm"
                  loading={save.isPending}
                  disabled={readOnly()}
                >
                  {t("common.save")}
                </Button>
              </SaveBar>
            </form>
          </Show>
        )}
      </QueryState>
    </>
  );
}
