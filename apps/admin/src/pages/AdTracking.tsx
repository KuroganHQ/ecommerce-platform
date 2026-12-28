import {
  Alert,
  Badge,
  Button,
  Card,
  Checkbox,
  Dialog,
  EmptyState,
  ErrorState,
  FieldGroup,
  linkClass,
  PermissionDenied,
  SelectField,
  showToast,
  TextField,
  type Tone,
} from "@platform/ui";
import { useSearchParams } from "@solidjs/router";
import {
  createInfiniteQuery,
  createMutation,
  createQuery,
  useQueryClient,
} from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { DeliveryResult } from "../components/DeliveryResult.tsx";
import { jumpTo } from "../components/Jumps.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { RowMenu } from "../components/Row.tsx";
import { errorMessage, formatDateTime, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { keepRowsOfSameShop, tenantKey, useMembership } from "../lib/me.ts";
import { useMarkets } from "../lib/queries.ts";

type Config = Schemas["AdPlatformConfig"];
type Platform = Schemas["AdPlatform"];
type Settings = Schemas["AdPlatformSettings"];
type Credentials = Schemas["AdPlatformCredentials"];
type SettingField = keyof Settings;
type CredentialField = keyof Credentials;
type Form = {
  enabled: boolean;
  test_mode: boolean;
  market_ids: string[];
  settings: Record<string, string>;
  credentials: Record<string, string>;
};

const PLATFORMS = ["meta", "ga4", "google_ads", "sklik"] as const;
const STATUSES = [
  "pending",
  "retrying",
  "paused",
  "sending",
  "succeeded",
  "dead",
  "cancelled",
  "skipped",
] as const;
const STATUS_TONE: Record<(typeof STATUSES)[number], Tone> = {
  pending: "neutral",
  retrying: "warning",
  paused: "warning",
  sending: "info",
  succeeded: "success",
  dead: "error",
  cancelled: "neutral",
  skipped: "neutral",
};
const EVENTS = [
  "page_view",
  "view_item",
  "add_to_cart",
  "begin_checkout",
  "purchase",
  "refund",
] as const;
const SETTING_FIELDS = [
  "pixel_id",
  "test_event_code",
  "measurement_id",
  "customer_id",
  "conversion_action_id",
  "login_customer_id",
  "sem_id",
] as const;
const CREDENTIAL_FIELDS = [
  "access_token",
  "api_secret",
  "client_id",
  "client_secret",
  "refresh_token",
] as const;
const NOTICES = [
  "sklik_no_browser_ids",
  "sklik_czk_only",
  "sklik_no_test_channel",
  "google_ads_purchases_only",
] as const;

const str = (v: string | string[] | undefined) => (Array.isArray(v) ? v[0] : v) ?? "";
const unavailable = (err: unknown) => err instanceof ApiError && err.status === 503;
const known = <T extends string>(list: readonly T[], v: string): T | undefined =>
  list.find((x) => x === v);

function platformName(p: string): string {
  const k = known(PLATFORMS, p);
  return k ? t(`adTracking.platforms.${k}`) : p;
}
function eventName(e: string): string {
  const k = known(EVENTS, e);
  return k ? t(`adTracking.events.${k}`) : e;
}
function fieldLabel(f: string): string {
  const s = known(SETTING_FIELDS, f);
  if (s) return t(`adTracking.fields.${s}`);
  const c = known(CREDENTIAL_FIELDS, f);
  return c ? t(`adTracking.fields.${c}`) : f;
}

function StatusBadge(props: { status: string }) {
  const k = known(STATUSES, props.status);
  return (
    <Badge tone={k ? STATUS_TONE[k] : "neutral"}>
      {k ? t(`adTracking.statuses.${k}`) : props.status}
    </Badge>
  );
}

function StateBadge(props: { config: Config }) {
  const c = () => props.config;
  return (
    <span class="flex flex-wrap gap-1">
      <Show when={c().enabled} fallback={<Badge tone="neutral">{t("adTracking.state.off")}</Badge>}>
        <Show when={c().paused} fallback={<Badge tone="success">{t("adTracking.state.on")}</Badge>}>
          <Badge tone="warning">{t("adTracking.state.paused")}</Badge>
        </Show>
      </Show>
      <Show when={c().test_mode}>
        <Badge tone="warning">{t("adTracking.state.test")}</Badge>
      </Show>
    </span>
  );
}

const wide = "hidden @2xl:table-cell";

export default function AdTracking() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const markets = useMarkets();
  const [params, setParams] = useSearchParams();
  const platformFilter = () => known(PLATFORMS, str(params.platform));
  const statusFilter = () => known(STATUSES, str(params.status));

  const [editing, setEditing] = createSignal<Config | null>(null);
  const [form, setForm] = createSignal<Form>({
    enabled: false,
    test_mode: false,
    market_ids: [],
    settings: {},
    credentials: {},
  });
  const [error, setError] = createSignal<string>();

  const list = createQuery(() => ({
    queryKey: tenantKey("ad-platforms"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/ad-platforms", { params: { header: tenantHeader() } })),
    enabled: can("admin"),
  }));

  const deliveries = createInfiniteQuery(() => ({
    queryKey: tenantKey("ad-deliveries", platformFilter() ?? "", statusFilter() ?? ""),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/ad-platforms/deliveries", {
          params: {
            header: tenantHeader(),
            query: {
              platform: platformFilter(),
              status: statusFilter(),
              cursor: pageParam,
              limit: 50,
            },
          },
        }),
      ),
    placeholderData: keepRowsOfSameShop,
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
    enabled: can("admin") && list.isSuccess,
  }));
  const rows = () => deliveries.data?.pages.flatMap((p) => p.items) ?? [];

  const refresh = () =>
    Promise.all([
      qc.invalidateQueries({ queryKey: tenantKey("ad-platforms") }),
      qc.invalidateQueries({ queryKey: tenantKey("ad-deliveries") }),
    ]);
  const toastError = (err: unknown) =>
    showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });

  const openForm = (c: Config) => {
    const settings: Record<string, string> = {};
    for (const f of c.setting_fields) settings[f] = c.settings[f as SettingField] ?? "";
    setForm({
      enabled: c.enabled,
      test_mode: c.test_mode,
      market_ids: [...c.market_ids],
      settings,
      credentials: {},
    });
    setError(undefined);
    setEditing(c);
  };

  const patch = (platform: Platform, body: Schemas["AdPlatformUpdate"]) =>
    unwrap(
      api.PATCH("/admin/v1/ad-platforms/{platform}", {
        params: { header: tenantHeader(), path: { platform } },
        body,
      }),
    );

  const save = createMutation(() => ({
    mutationFn: async () => {
      const target = editing();
      if (!target) return;
      const f = form();
      const settings: Settings = {};
      for (const [k, v] of Object.entries(f.settings))
        if (v.trim()) settings[k as SettingField] = v.trim();
      const entered = Object.entries(f.credentials).filter(([, v]) => v.trim());
      const credentials: Credentials = {};
      for (const [k, v] of entered) credentials[k as CredentialField] = v.trim();
      await patch(target.platform, {
        enabled: f.enabled,
        test_mode: f.test_mode,
        market_ids: f.market_ids,
        settings,
        ...(entered.length ? { credentials } : {}),
      });
    },
    onSuccess: async () => {
      setEditing(null);
      await refresh();
      showToast({ title: t("adTracking.saved"), closeLabel: t("common.close") });
    },
    onError: (err) => setError(errorMessage(err)),
  }));

  const pause = createMutation(() => ({
    mutationFn: (c: Config) => patch(c.platform, { paused: !c.paused }),
    onSuccess: async (c) => {
      await refresh();
      showToast({
        title: c.paused ? t("adTracking.paused") : t("adTracking.resumed"),
        closeLabel: t("common.close"),
      });
    },
    onError: toastError,
  }));

  const test = createMutation(() => ({
    mutationFn: (platform: Platform) =>
      unwrap(
        api.POST("/admin/v1/ad-platforms/{platform}/test", {
          params: { header: tenantHeader(), path: { platform } },
        }),
      ),
    onSuccess: (r, platform) =>
      showToast({
        title: r.ok
          ? t("adTracking.testOk", { platform: platformName(platform) })
          : t("adTracking.testFailed", { platform: platformName(platform) }),
        description: r.response_code ? `${r.message} (HTTP ${r.response_code})` : r.message,
        tone: r.ok ? "success" : "error",
        closeLabel: t("common.close"),
      }),
    onError: toastError,
  }));

  const toggleMarket = (id: string, on: boolean) =>
    setForm((f) => ({
      ...f,
      market_ids: on ? [...f.market_ids, id] : f.market_ids.filter((m) => m !== id),
    }));
  const marketNames = (ids: string[]) =>
    ids.map((id) => markets.data?.items.find((m) => m.id === id)?.name ?? id).join(", ") || "—";

  const result = (d: Schemas["AdDelivery"], platforms: Config[]) => (
    <DeliveryResult
      of={d.status === "succeeded" ? { ...d, response_code: null } : d}
      badge={<StatusBadge status={d.status} />}
    >
      <Show
        when={
          (d.status === "dead" || d.status === "retrying") &&
          platforms.find((c) => c.platform === d.platform)
        }
      >
        {(c) => (
          <button type="button" class={`text-xs ${linkClass}`} onClick={() => openForm(c())}>
            {t("adTracking.openSettings")}
            <span class="sr-only">: {platformName(d.platform)}</span>
          </button>
        )}
      </Show>
    </DeliveryResult>
  );

  return (
    <Show
      when={can("admin")}
      fallback={
        <>
          <PageHeader title={t("adTracking.title")} />
          <PermissionDenied
            title={t("common.forbiddenTitle")}
            description={t("common.forbiddenDesc")}
          />
        </>
      }
    >
      <PageHeader title={t("adTracking.title")} description={t("adTracking.lead")} />
      <Show
        when={!unavailable(list.error)}
        fallback={
          <ErrorState
            title={t("adTracking.unavailableTitle")}
            description={t("adTracking.unavailableDesc")}
          />
        }
      >
        <QueryState query={list}>
          {(data) => (
            <div class="flex flex-col gap-4">
              <Card
                padding="none"
                footer={<p class="text-sm text-muted-foreground">{t("adTracking.consentNote")}</p>}
              >
                <table class={tableClass} aria-label={t("adTracking.platformsLabel")}>
                  <thead>
                    <tr>
                      <Th>{t("adTracking.platform")}</Th>
                      <Th class={wide}>{t("adTracking.status")}</Th>
                      <Th class={wide}>{t("adTracking.markets")}</Th>
                      <Th srOnly>{t("common.actions")}</Th>
                    </tr>
                  </thead>
                  <tbody>
                    <For each={data.items}>
                      {(c) => (
                        <tr class="align-top" data-platform={c.platform}>
                          <td class={tdClass}>
                            <p class="font-semibold text-heading">{platformName(c.platform)}</p>
                            <p class="text-xs text-muted-foreground">
                              {t("adTracking.sends", {
                                events: c.events.map(eventName).join(", "),
                              })}
                            </p>
                            <Show
                              when={c.credential_fields.length > 0}
                              fallback={
                                <p class="text-xs text-muted-foreground">
                                  {t("adTracking.noKeyNeeded")}
                                </p>
                              }
                            >
                              <Show when={c.credentials_hint}>
                                {(hint) => (
                                  <p class="text-xs text-muted-foreground">
                                    {t("adTracking.credentialsEnding", { hint: hint() })}
                                  </p>
                                )}
                              </Show>
                            </Show>
                            <Show
                              when={rows().some(
                                (d) => d.platform === c.platform && d.status === "dead",
                              )}
                            >
                              <p class="mt-1 text-xs text-error-700">
                                {t("adTracking.someFailed")}{" "}
                                <button
                                  type="button"
                                  class={linkClass}
                                  onClick={() => {
                                    setParams({ platform: c.platform, status: "dead" });
                                    jumpTo("ad-deliveries");
                                  }}
                                >
                                  {t("adTracking.showFailed")}
                                  <span class="sr-only">: {platformName(c.platform)}</span>
                                </button>
                              </p>
                            </Show>
                            <div class="mt-1 text-xs text-muted-foreground @2xl:hidden">
                              <StateBadge config={c} />
                              <Show when={c.market_ids.length}>
                                <p class="mt-1">{marketNames(c.market_ids)}</p>
                              </Show>
                            </div>
                          </td>
                          <td class={`${tdClass} ${wide}`}>
                            <StateBadge config={c} />
                          </td>
                          <td class={`${tdClass} ${wide}`}>{marketNames(c.market_ids)}</td>
                          <td class={tdClass}>
                            <div class="flex items-center justify-end gap-1">
                              <Button size="small" onClick={() => openForm(c)}>
                                {t(c.complete ? "adTracking.change" : "adTracking.setUp")}
                                <span class="sr-only">: {platformName(c.platform)}</span>
                              </Button>
                              <Show when={c.complete}>
                                <RowMenu
                                  name={platformName(c.platform)}
                                  items={[
                                    {
                                      label: t("adTracking.test"),
                                      icon: "connected",
                                      onSelect: () => test.mutate(c.platform),
                                    },
                                    ...(c.enabled
                                      ? [
                                          {
                                            label: t(
                                              c.paused ? "adTracking.resume" : "adTracking.pause",
                                            ),
                                            icon: "power" as const,
                                            onSelect: () => pause.mutate(c),
                                          },
                                        ]
                                      : []),
                                  ]}
                                />
                              </Show>
                            </div>
                          </td>
                        </tr>
                      )}
                    </For>
                  </tbody>
                </table>
              </Card>

              <section aria-labelledby="ad-deliveries" class="flex min-w-0 flex-col gap-3 pt-4">
                <div class="flex flex-col gap-1">
                  <h2 id="ad-deliveries" class="text-base font-semibold text-heading">
                    {t("adTracking.deliveries")}
                  </h2>
                  <p class="text-sm text-muted-foreground">{t("adTracking.deliveriesDesc")}</p>
                </div>
                <div class="flex flex-wrap items-center gap-2">
                  <SelectField
                    hideLabel
                    class="min-w-36 max-sm:flex-1 sm:w-56"
                    label={t("adTracking.platform")}
                    value={platformFilter() ?? ""}
                    options={[
                      { value: "", label: t("adTracking.allPlatforms") },
                      ...PLATFORMS.map((p) => ({ value: p, label: platformName(p) })),
                    ]}
                    onChange={(v) => setParams({ platform: v || undefined })}
                  />
                  <SelectField
                    hideLabel
                    class="min-w-36 max-sm:flex-1 sm:w-48"
                    label={t("adTracking.status")}
                    value={statusFilter() ?? ""}
                    options={[
                      { value: "", label: t("adTracking.allStatuses") },
                      ...STATUSES.map((s) => ({ value: s, label: t(`adTracking.statuses.${s}`) })),
                    ]}
                    onChange={(v) => setParams({ status: v || undefined })}
                  />
                  <Button
                    icon="retry"
                    loading={deliveries.isRefetching && !deliveries.isFetchingNextPage}
                    onClick={() => void deliveries.refetch()}
                  >
                    {t("adTracking.refresh")}
                  </Button>
                </div>
                <QueryState query={deliveries}>
                  {() => (
                    <Show
                      when={rows().length > 0}
                      fallback={
                        <EmptyState
                          icon="export"
                          title={t("adTracking.noDeliveries")}
                          description={t("adTracking.noDeliveriesDesc")}
                        />
                      }
                    >
                      <Card
                        padding="none"
                        footer={
                          deliveries.hasNextPage ? (
                            <Button
                              loading={deliveries.isFetchingNextPage}
                              onClick={() => void deliveries.fetchNextPage()}
                            >
                              {t("common.loadMore")}
                            </Button>
                          ) : undefined
                        }
                      >
                        <table class={tableClass} aria-labelledby="ad-deliveries">
                          <thead>
                            <tr>
                              <Th>{t("adTracking.event")}</Th>
                              <Th class={wide}>{t("adTracking.result")}</Th>
                            </tr>
                          </thead>
                          <tbody>
                            <For each={rows()}>
                              {(d) => (
                                <tr data-status={d.status}>
                                  <td class={tdClass}>
                                    <p>
                                      <span class="font-semibold text-heading">
                                        {platformName(d.platform)}
                                      </span>
                                      : {eventName(d.event_name)}
                                    </p>
                                    <p class="figures text-xs text-muted-foreground">
                                      {t("adTracking.queuedAt", {
                                        at: formatDateTime(d.created_at),
                                      })}
                                    </p>
                                    <div class="mt-1 @2xl:hidden">{result(d, data.items)}</div>
                                  </td>
                                  <td class={`${tdClass} ${wide}`}>{result(d, data.items)}</td>
                                </tr>
                              )}
                            </For>
                          </tbody>
                        </table>
                      </Card>
                    </Show>
                  )}
                </QueryState>
              </section>
            </div>
          )}
        </QueryState>
      </Show>

      <Dialog
        open={editing() !== null}
        onOpenChange={(o) => !o && setEditing(null)}
        title={t("adTracking.configureTitle", {
          platform: platformName(editing()?.platform ?? ""),
        })}
      >
        <Show when={editing()}>
          {(c) => (
            <form
              class="flex flex-col gap-4"
              onSubmit={(e) => {
                e.preventDefault();
                save.mutate();
              }}
            >
              <For each={c().notices}>
                {(n) => {
                  const k = known(NOTICES, n);
                  return <Alert tone="info">{k ? t(`adTracking.notices.${k}`) : n}</Alert>;
                }}
              </For>
              <For each={c().setting_fields}>
                {(f) => (
                  <TextField
                    label={fieldLabel(f)}
                    inputClass="figures"
                    value={form().settings[f] ?? ""}
                    onChange={(v) =>
                      setForm((s) => ({ ...s, settings: { ...s.settings, [f]: v } }))
                    }
                    maxLength={64}
                  />
                )}
              </For>
              <Show when={c().credential_fields.length > 0}>
                <FieldGroup
                  legend={t("adTracking.credentials")}
                  description={
                    c().has_credentials
                      ? t("adTracking.credentialsKeep")
                      : t("adTracking.credentialsHint")
                  }
                >
                  <div class="flex flex-col gap-3">
                    <For each={c().credential_fields}>
                      {(f) => (
                        <TextField
                          label={fieldLabel(f)}
                          type="password"
                          autocomplete="off"
                          inputClass="figures"
                          value={form().credentials[f] ?? ""}
                          onChange={(v) =>
                            setForm((s) => ({
                              ...s,
                              credentials: { ...s.credentials, [f]: v },
                            }))
                          }
                          maxLength={2048}
                        />
                      )}
                    </For>
                  </div>
                </FieldGroup>
              </Show>
              <FieldGroup
                legend={t("adTracking.markets")}
                description={t("adTracking.marketsHint")}
              >
                <div class="flex flex-col gap-1.5">
                  <For each={markets.data?.items ?? []}>
                    {(m) => (
                      <Checkbox
                        label={`${m.name} (${m.currency})`}
                        checked={form().market_ids.includes(m.id)}
                        onChange={(on) => toggleMarket(m.id, on)}
                      />
                    )}
                  </For>
                </div>
              </FieldGroup>
              <Checkbox
                label={t("adTracking.testMode")}
                description={t("adTracking.testModeHint")}
                checked={form().test_mode}
                onChange={(test_mode) => setForm((f) => ({ ...f, test_mode }))}
              />
              <Checkbox
                label={t("adTracking.enabled")}
                description={t("adTracking.enabledHint")}
                checked={form().enabled}
                onChange={(enabled) => setForm((f) => ({ ...f, enabled }))}
              />
              <Show when={error()}>
                <Alert tone="error">{error()}</Alert>
              </Show>
              <div class="flex justify-end gap-2">
                <Button onClick={() => setEditing(null)}>{t("common.cancel")}</Button>
                <Button type="submit" variant="confirm" loading={save.isPending}>
                  {t("common.save")}
                </Button>
              </div>
            </form>
          )}
        </Show>
      </Dialog>
    </Show>
  );
}
