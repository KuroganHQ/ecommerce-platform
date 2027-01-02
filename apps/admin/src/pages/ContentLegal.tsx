import {
  Alert,
  Badge,
  Button,
  Card,
  Checkbox,
  LoadingState,
  linkClass,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Show } from "solid-js";
import { useHashTarget } from "../components/order/shared.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { languageInText, languageName, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { contentError, refusal, useContentPages } from "../lib/content-api.ts";
import { lacksLegalPage, legalInput, legalPageOf, missingLabel } from "../lib/content-form.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { CONTENT_LOCALES } from "../lib/product-form.ts";
import { useHomeMarket } from "../lib/queries.ts";
import { countryName, EU_COUNTRIES, homeCountry } from "./TaxProfile.tsx";

const FIELDS = [
  "company_name",
  "company_id",
  "street",
  "city",
  "postal_code",
  "country",
  "email",
  "phone",
  "registry",
  "returns_address",
] as const;
const TYPES = ["terms", "privacy", "cookies", "withdrawal", "complaints", "reviews"] as const;
const FIX = {
  legal_entity: "#legal-entity",
  legal_pages: "#legal-pages",
  tax_profile: "/settings/tax",
  gpsr: "/products",
};
export default function ContentLegal() {
  const { can } = useMembership();
  const qc = useQueryClient();
  const report = createQuery(() => ({
    queryKey: tenantKey("go-live"),
    queryFn: () => unwrap(api.GET("/admin/v1/go-live", { params: { header: tenantHeader() } })),
  }));
  const entity = createQuery(() => ({
    queryKey: tenantKey("legal-entity"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/legal-entity", { params: { header: tenantHeader() } })),
  }));
  const pages = useContentPages();
  useHashTarget(() => report.data && entity.data, "start");
  const [draft, setDraft] = createSignal<Schemas["LegalEntity"]>({
    company_name: "",
    company_id: "",
    street: "",
    city: "",
    postal_code: "",
    country: "",
    email: "",
    phone: "",
    registry: "",
    returns_address: "",
  });
  const home = useHomeMarket();
  const [loaded, setLoaded] = createSignal(""),
    [error, setError] = createSignal<string>(),
    [pickedLocales, setLocales] = createSignal<string[]>(),
    [installed, setInstalled] = createSignal<Schemas["InstallResult"]>();
  const locales = () =>
    pickedLocales() ??
    CONTENT_LOCALES.filter((l) => home.settled() && l === (home.market()?.default_locale ?? "cs"));
  const formOf = () => JSON.stringify(tenantKey("legal-entity"));
  createEffect(() => {
    const key = formOf();
    if (entity.data && home.settled() && loaded() !== key) {
      const saved = legalInput(entity.data);
      setDraft({ ...saved, country: saved.country || (homeCountry(home.market()) ?? "") });
      setLoaded(key);
      setInstalled(undefined);
      setError(undefined);
    }
  });
  const save = createMutation(() => ({
    mutationFn: () => {
      setError(undefined);
      return unwrap(
        api.PUT("/admin/v1/legal-entity", {
          params: { header: tenantHeader() },
          body: legalInput(draft()),
        }),
      );
    },
    onSuccess: () => {
      void entity.refetch();
      void report.refetch();
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    },
    onError: (e: unknown) => setError(contentError(e)),
  }));
  const install = createMutation(() => ({
    mutationFn: () => {
      setError(undefined);
      return unwrap(
        api.POST("/admin/v1/legal/templates/install", {
          params: { header: tenantHeader() },
          body: { locales: locales(), types: [] },
        }),
      );
    },
    onSuccess: (result) => {
      void qc.invalidateQueries({ queryKey: tenantKey("content-pages") });
      setInstalled(result);
      void report.refetch();
    },
    onError: (e: unknown) => setError(contentError(e)),
  }));
  const publish = createMutation(() => ({
    mutationFn: () => {
      setError(undefined);
      return unwrap(api.POST("/admin/v1/legal/publish", { params: { header: tenantHeader() } }));
    },
    onSuccess: (result) => {
      showToast({
        title: plural("content.publishedLegal", result.published.length),
        closeLabel: t("common.close"),
      });
      void qc.invalidateQueries({ queryKey: tenantKey("content-pages") });
      void qc.invalidateQueries({ queryKey: tenantKey("todo") });
      void report.refetch();
    },
    onError: (e: unknown) => setError(refusal(e)),
  }));
  const published = () => report.data?.checks.find((c) => c.code === "legal_pages")?.ok;
  const creatable = (check: Schemas["GoLiveCheck"]) =>
    can("admin") && !!pages.data && lacksLegalPage(check.missing, pages.data.items);
  const companyAddress = () => {
    const place = `${draft().postal_code} ${draft().city}`.trim();
    return [draft().street, place].filter(Boolean).join(", ") || "—";
  };
  const countries = () => [...new Set([draft().country, ...EU_COUNTRIES])];
  const labels = () =>
    Object.fromEntries([...FIELDS, ...TYPES].map((key) => [key, t(`content.${key}`)]));
  const label = (missing: string) =>
    missingLabel(missing, labels(), languageInText, t("content.unfinished"));
  return (
    <>
      <PageHeader title={t("content.legal")} description={t("content.legalDesc")} />
      <div class="flex max-w-4xl flex-col gap-4">
        <QueryState query={report}>
          {(data) => (
            <Card
              id="legal-checklist"
              aria-label={t("content.checklist")}
              padding="none"
              title={t("content.checklist")}
              footer={
                <p class="text-sm text-muted-foreground">
                  {t("content.beyondLegal")}{" "}
                  <A href="/settings/payments" class={linkClass}>
                    {t("payments.title")}
                  </A>
                  .
                </p>
              }
              actions={
                <Badge tone={data.ready ? "success" : "turn"}>
                  {t(data.ready ? "content.ready" : "content.notReady")}
                </Badge>
              }
            >
              <ul class="divide-y divide-border">
                <For each={data.checks}>
                  {(check) => (
                    <li class="px-4 sm:px-5 py-3">
                      <div class="flex flex-wrap items-center gap-2">
                        <h3 class="text-sm font-semibold text-heading">
                          {t(`content.${check.code}`)}
                        </h3>
                        <Badge tone={check.ok ? "success" : "turn"}>
                          {t(check.ok ? "content.ok" : "content.missing")}
                        </Badge>
                        <Show when={check.code === "legal_pages"}>
                          <A
                            class={`ml-auto text-sm ${linkClass}`}
                            href={creatable(check) ? FIX.legal_pages : "/content/pages"}
                          >
                            {t(creatable(check) ? "content.createMissing" : "content.viewPages")}
                          </A>
                        </Show>
                        <Show when={!check.ok && check.code !== "legal_pages"}>
                          <A class={`ml-auto text-sm ${linkClass}`} href={FIX[check.code]}>
                            {t("content.fix")}
                            <span class="sr-only">: {t(`content.${check.code}`)}</span>
                          </A>
                        </Show>
                      </div>
                      <ul class="mt-1 grid list-inside list-disc gap-1 text-sm text-muted-foreground">
                        <For each={check.missing}>
                          {(value) => (
                            <li>
                              <Show
                                when={
                                  check.code === "legal_pages" &&
                                  legalPageOf(value, pages.data?.items ?? [])
                                }
                                fallback={label(value)}
                              >
                                {(page) => (
                                  <A href={`/content/pages/${page().id}`} class={linkClass}>
                                    {label(value)}
                                  </A>
                                )}
                              </Show>
                            </li>
                          )}
                        </For>
                      </ul>
                      <Show when={check.missing_count > check.missing.length}>
                        <p class="text-sm text-muted-foreground">
                          {t("content.truncated")} ({check.missing_count})
                        </p>
                      </Show>
                    </li>
                  )}
                </For>
              </ul>
            </Card>
          )}
        </QueryState>
        <Show
          when={
            report.data?.drafts.finished.length || report.data?.drafts.unfinished.length
              ? report.data.drafts
              : undefined
          }
        >
          {(drafts) => (
            <Card
              aria-label={t("content.draftsTitle")}
              title={t("content.draftsTitle")}
              description={t("content.notice")}
            >
              <div class="flex flex-col gap-4 text-sm">
                <Show when={drafts().finished.length}>
                  <div class="flex flex-col gap-2">
                    <h3 class="font-semibold text-heading">{t("content.draftsFinished")}</h3>
                    <ul class="flex flex-wrap gap-x-4 gap-y-1">
                      <For each={drafts().finished}>
                        {(page) => (
                          <li>
                            <A href={`/content/pages/${page.page_id}`} class={linkClass}>
                              {t(`content.${page.legal_type}`)}
                            </A>
                          </li>
                        )}
                      </For>
                    </ul>
                    <Button
                      class="self-start"
                      variant="confirm"
                      category="secondary"
                      loading={publish.isPending}
                      onClick={() => publish.mutate()}
                    >
                      {plural("content.publishLegal", drafts().finished.length)}
                    </Button>
                  </div>
                </Show>
                <Show when={drafts().unfinished.length}>
                  <div class="flex flex-col gap-2">
                    <h3 class="font-semibold text-heading">{t("content.draftsUnfinished")}</h3>
                    <ul class="flex flex-col gap-1">
                      <For each={drafts().unfinished}>
                        {(page) => (
                          <li>
                            <A href={`/content/pages/${page.page_id}`} class={linkClass}>
                              {t(`content.${page.legal_type}`)} ({languageInText(page.locale)})
                            </A>
                            : {t(`content.legalGaps.${page.gap}`)}
                          </li>
                        )}
                      </For>
                    </ul>
                  </div>
                </Show>
              </div>
            </Card>
          )}
        </Show>
        <Show when={error()}>
          <Alert tone="error">{error()}</Alert>
        </Show>
        <Card
          id="legal-entity"
          aria-label={t("content.legal_entity")}
          title={t("content.legal_entity")}
        >
          <Show when={!can("admin")}>
            <Alert tone="info" class="mb-4">
              {t("content.readOnly")}
            </Alert>
          </Show>
          <QueryState query={entity}>
            {() => (
              <Show
                when={loaded() === formOf()}
                fallback={<LoadingState label={t("common.loading")} />}
              >
                <form
                  onSubmit={(e) => {
                    e.preventDefault();
                    if (can("admin")) save.mutate();
                  }}
                  class="flex flex-col gap-5"
                >
                  <div class="grid gap-5 sm:grid-cols-2">
                    <For each={FIELDS}>
                      {(field) =>
                        field === "country" ? (
                          <SelectField
                            label={t("content.country")}
                            value={draft().country}
                            disabled={!can("admin")}
                            options={countries().map((c) => ({
                              value: c,
                              label: c ? countryName(c) : t("content.chooseCountry"),
                            }))}
                            onChange={(country) => setDraft((d) => ({ ...d, country }))}
                          />
                        ) : (
                          <TextField
                            label={t(`content.${field}`)}
                            value={draft()[field]}
                            readOnly={!can("admin")}
                            description={
                              field === "returns_address"
                                ? t("content.returnsEmpty", { address: companyAddress() })
                                : undefined
                            }
                            type={field === "email" ? "email" : field === "phone" ? "tel" : "text"}
                            onChange={(value) => setDraft((d) => ({ ...d, [field]: value }))}
                          />
                        )
                      }
                    </For>
                  </div>
                  <Show when={can("admin")}>
                    <div class="border-t border-border pt-4">
                      <Button type="submit" variant="confirm" loading={save.isPending}>
                        {t("common.save")}
                      </Button>
                    </div>
                  </Show>
                </form>
              </Show>
            )}
          </QueryState>
        </Card>
        <Card
          id="legal-pages"
          aria-label={t("content.installTitle")}
          title={t("content.installTitle")}
          description={t(published() ? "content.allPublished" : "content.installDesc")}
          footer={
            published() ? undefined : (
              <A href="/content/pages" class={`text-sm ${linkClass}`}>
                {t("content.openPages")}
              </A>
            )
          }
        >
          <div class="flex flex-col gap-4">
            <Alert tone="warning">{t("content.notice")}</Alert>
            <Show when={can("admin")}>
              <div class="flex flex-wrap gap-4">
                <For each={CONTENT_LOCALES}>
                  {(l) => (
                    <Checkbox
                      label={languageName(l)}
                      checked={locales().includes(l)}
                      onChange={(on) =>
                        setLocales(on ? [...locales(), l] : locales().filter((x) => x !== l))
                      }
                    />
                  )}
                </For>
              </div>
              <Button
                class="self-start"
                disabled={!locales().length}
                loading={install.isPending}
                onClick={() => install.mutate()}
              >
                {t("content.install")}
              </Button>
            </Show>
            <Show when={installed()}>
              {(result) => (
                <Alert live tone="success">
                  {t("content.installed", {
                    created: result().created.length,
                    skipped: result().skipped.length,
                  })}
                </Alert>
              )}
            </Show>
          </div>
        </Card>
      </div>
    </>
  );
}
