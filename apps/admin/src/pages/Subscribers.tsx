import {
  Badge,
  Button,
  Card,
  Collapse,
  ConfirmDialog,
  Dialog,
  EmptyState,
  linkClass,
  SearchBox,
  SelectField,
  showToast,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createInfiniteQuery, createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { RowMenu, rowTitleClass } from "../components/Row.tsx";
import {
  errorMessage,
  formatDate,
  formatDateTime,
  LOCALES,
  languageName,
  plural,
  t,
} from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { subscriberTone } from "../lib/marketing.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useMarkets } from "../lib/queries.ts";

type Subscriber = Schemas["Subscriber"];
type Status = Schemas["Status"];
const STATUSES: Status[] = ["subscribed", "pending", "unsubscribed", "bounced", "complained"];
const SOURCES = ["form", "resubscribe", "import"] as const;

const sourceName = (code: string) => {
  const known = SOURCES.find((s) => s === code);
  return known ? t(`marketing.source_${known}`) : code;
};

export default function Subscribers() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const markets = useMarkets();
  const [q, setQ] = createSignal("");
  const [status, setStatus] = createSignal<Status | "">("");
  const [locale, setLocale] = createSignal("");
  const [market, setMarket] = createSignal("");
  const [leaving, setLeaving] = createSignal<Subscriber | null>(null);
  const [exporting, setExporting] = createSignal(false);
  const [askingExport, setAskingExport] = createSignal(false);
  const [record, setRecord] = createSignal<Subscriber>();

  const filters = () => ({
    q: q().trim() || undefined,
    status: status() || undefined,
    locale: locale() || undefined,
    market_id: market() || undefined,
  });
  const list = createInfiniteQuery(() => ({
    queryKey: tenantKey("subscribers", filters()),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/subscribers", {
          params: { header: tenantHeader(), query: { ...filters(), limit: 50, cursor: pageParam } },
        }),
      ),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  }));
  const rows = () => list.data?.pages.flatMap((p) => p.items) ?? [];
  const total = () => list.data?.pages[0]?.total;
  const counts = () => list.data?.pages[0]?.by_status ?? {};
  const marketName = (id: string) => markets.data?.items.find((m) => m.id === id)?.name ?? "";
  const filtered = () => Object.values(filters()).some(Boolean);
  const clear = () => {
    setQ("");
    setStatus("");
    setLocale("");
    setMarket("");
  };

  const exportWho = () => {
    const count = total();
    if (count !== undefined) return plural("marketing.exportWho", count);
    return t(list.isError ? "marketing.countFailed" : "common.loading");
  };

  const unsubscribe = createMutation(() => ({
    mutationFn: (id: string) =>
      unwrap(
        api.POST("/admin/v1/subscribers/{id}/unsubscribe", {
          params: { header: tenantHeader(), path: { id } },
        }),
      ),
    onSuccess: async () => {
      setLeaving(null);
      await qc.invalidateQueries({ queryKey: tenantKey("subscribers") });
      showToast({ title: t("marketing.unsubscribed"), closeLabel: t("common.close") });
    },
    onError: (err) => {
      setLeaving(null);
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
    },
  }));

  // The API asks for a recent sign-in (401 reauth_required); the API client shows the
  // re-authentication dialog and retries, so this only sees the final outcome.
  const exportCsv = async () => {
    setExporting(true);
    try {
      const csv = await unwrap(
        api.GET("/admin/v1/subscribers/export", {
          params: { header: tenantHeader(), query: filters() },
          parseAs: "text",
        }),
      );
      const url = URL.createObjectURL(new Blob([csv], { type: "text/csv;charset=utf-8" }));
      const a = document.createElement("a");
      a.href = url;
      a.download = "subscribers.csv";
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 0);
      setAskingExport(false);
    } catch (err) {
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
    } finally {
      setExporting(false);
    }
  };

  return (
    <>
      <PageHeader
        title={t("marketing.subscribers")}
        description={t("marketing.subscribersDesc")}
        actions={
          <Show when={can("admin")}>
            <Button icon="export" onClick={() => setAskingExport(true)}>
              {t("marketing.export")}
            </Button>
          </Show>
        }
      />
      <div class="mb-4 flex flex-wrap items-center gap-2">
        <SearchBox
          class="grow basis-full @3xl:basis-60"
          label={t("marketing.searchEmail")}
          placeholder={t("marketing.searchEmail")}
          clearLabel={t("common.clearSearch")}
          value={q()}
          onChange={setQ}
        />
        <SelectField
          hideLabel
          class="grow basis-36 @3xl:grow-0 @3xl:basis-44"
          label={t("marketing.status")}
          value={status()}
          options={[
            { value: "", label: t("marketing.allStatuses") },
            ...STATUSES.map((s) => ({ value: s, label: t(`marketing.status_${s}`) })),
          ]}
          onChange={(v) => setStatus(STATUSES.find((s) => s === v) ?? "")}
        />
        <SelectField
          hideLabel
          class="grow basis-36 @3xl:grow-0 @3xl:basis-40"
          label={t("marketing.language")}
          value={locale()}
          options={[
            { value: "", label: t("marketing.allLanguages") },
            ...LOCALES.map((l) => ({ value: l, label: t(`common.locale_${l}`) })),
          ]}
          onChange={setLocale}
        />
        <Show when={(markets.data?.items.length ?? 0) > 1}>
          <SelectField
            hideLabel
            class="grow basis-36 @3xl:grow-0 @3xl:basis-40"
            label={t("marketing.market")}
            value={market()}
            options={[
              { value: "", label: t("marketing.allMarkets") },
              ...(markets.data?.items ?? []).map((m) => ({ value: m.id, label: m.name })),
            ]}
            onChange={setMarket}
          />
        </Show>
      </div>
      <QueryState query={list}>
        {() => (
          <Show
            when={rows().length > 0}
            fallback={
              <Show
                when={filtered()}
                fallback={
                  <EmptyState
                    icon="mail"
                    title={t("marketing.noSubscribers")}
                    description={t("marketing.noSubscribersDesc")}
                  />
                }
              >
                <EmptyState
                  icon="search"
                  title={t("marketing.noMatch")}
                  description={t("marketing.noMatchDesc")}
                  action={<Button onClick={clear}>{t("marketing.clearFilters")}</Button>}
                />
              </Show>
            }
          >
            <Card
              padding="none"
              footer={
                list.hasNextPage ? (
                  <Button
                    loading={list.isFetchingNextPage}
                    onClick={() => void list.fetchNextPage()}
                  >
                    {t("common.loadMore")}
                  </Button>
                ) : undefined
              }
            >
              <p
                role="status"
                class="border-b border-border bg-subtle px-4 sm:px-5 py-2 text-sm text-muted-foreground"
              >
                {plural("marketing.count", total() ?? 0)}
                <Show when={!status()}>
                  {": "}
                  <For each={STATUSES.filter((s) => counts()[s])}>
                    {(s, i) => (
                      <>
                        {i() > 0 && ", "}
                        <button type="button" class={linkClass} onClick={() => setStatus(s)}>
                          {t(`marketing.status_${s}`).toLocaleLowerCase()} {counts()[s]}
                        </button>
                      </>
                    )}
                  </For>
                </Show>
              </p>
              <table class={tableClass}>
                <thead>
                  <tr>
                    <Th>{t("marketing.email")}</Th>
                    <Th class="hidden @2xl:table-cell">{t("marketing.status")}</Th>
                    <Th class="hidden @3xl:table-cell">{t("marketing.language")}</Th>
                    <Th class="hidden @2xl:table-cell">{t("marketing.consent")}</Th>
                    <Th srOnly>{t("common.actions")}</Th>
                  </tr>
                </thead>
                <tbody>
                  <For each={rows()}>
                    {(s) => {
                      const badge = () => (
                        <Badge tone={subscriberTone[s.status]}>
                          {t(`marketing.status_${s.status}`)}
                        </Badge>
                      );
                      const consent = () =>
                        s.confirmed_at
                          ? t("marketing.consentOn", { date: formatDate(s.confirmed_at) })
                          : t("marketing.requestedOn", { date: formatDate(s.requested_at) });
                      const open = () => s.status === "subscribed" || s.status === "pending";
                      return (
                        <tr class="relative hover:bg-subtle">
                          <td class={tdClass}>
                            <Show
                              when={s.customer_id}
                              fallback={
                                <span class="wrap-anywhere font-semibold text-heading">
                                  {s.email}
                                </span>
                              }
                            >
                              {(id) => (
                                <A class={rowTitleClass} href={`/customers/${id()}`}>
                                  {s.email}
                                </A>
                              )}
                            </Show>
                            <p class="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground @2xl:hidden">
                              {badge()}
                              {consent()}
                            </p>
                            <Collapse
                              class="relative z-10 mt-1 text-xs @3xl:hidden"
                              summary={
                                <>
                                  {t("marketing.details")}
                                  <span class="sr-only">: {s.email}</span>
                                </>
                              }
                            >
                              <dl class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5 [&_dt]:text-muted-foreground">
                                <dt>{t("marketing.language")}</dt>
                                <dd>{languageName(s.locale)}</dd>
                                <dt>{t("marketing.market")}</dt>
                                <dd>{marketName(s.market_id)}</dd>
                                <dt>{t("marketing.consent")}</dt>
                                <dd>
                                  {consent()}, {sourceName(s.source).toLocaleLowerCase()}
                                </dd>
                              </dl>
                            </Collapse>
                          </td>
                          <td class={`${tdClass} hidden @2xl:table-cell`}>{badge()}</td>
                          <td class={`${tdClass} hidden @3xl:table-cell`}>
                            {languageName(s.locale)}
                            <p class="text-xs text-muted-foreground">{marketName(s.market_id)}</p>
                          </td>
                          <td class={`${tdClass} hidden @2xl:table-cell`}>
                            {consent()}
                            <p class="text-xs text-muted-foreground">{sourceName(s.source)}</p>
                          </td>
                          <td class={`${tdClass} w-10 text-right @max-2xl:pl-0`}>
                            <RowMenu
                              name={s.email}
                              items={[
                                {
                                  label: t("marketing.consentRecord"),
                                  onSelect: () => setRecord(s),
                                },
                                ...(open()
                                  ? [
                                      {
                                        label: t("marketing.unsubscribe"),
                                        danger: true,
                                        onSelect: () => setLeaving(s),
                                      },
                                    ]
                                  : []),
                              ]}
                            />
                          </td>
                        </tr>
                      );
                    }}
                  </For>
                </tbody>
              </table>
            </Card>
          </Show>
        )}
      </QueryState>

      <Dialog
        open={askingExport()}
        onOpenChange={setAskingExport}
        size="sm"
        title={t("marketing.exportTitle")}
        description={exportWho()}
        footer={
          <>
            <Button onClick={() => setAskingExport(false)}>{t("common.cancel")}</Button>
            <Button
              variant="confirm"
              loading={exporting()}
              disabled={total() === undefined && !list.isError}
              onClick={() => void exportCsv()}
            >
              {t("marketing.exportDownload")}
            </Button>
          </>
        }
      >
        <p class="text-sm">{t("marketing.exportWhat")}</p>
      </Dialog>

      <Show keyed when={record()}>
        {(s) => (
          <Dialog
            open
            onOpenChange={(open) => !open && setRecord(undefined)}
            size="sm"
            title={t("marketing.consentRecord")}
            description={s.email}
            footer={<Button onClick={() => setRecord(undefined)}>{t("common.close")}</Button>}
          >
            <dl class="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 text-sm [&_dt]:text-muted-foreground">
              <dt>{t("marketing.signedUpAt")}</dt>
              <dd class="figures">{formatDateTime(s.requested_at)}</dd>
              <dt>{t("marketing.confirmedAt")}</dt>
              <dd class="figures">
                {s.confirmed_at ? formatDateTime(s.confirmed_at) : t("marketing.notConfirmed")}
              </dd>
              <Show when={s.unsubscribed_at}>
                {(at) => (
                  <>
                    <dt>{t("marketing.unsubscribedAt")}</dt>
                    <dd class="figures">{formatDateTime(at())}</dd>
                  </>
                )}
              </Show>
              <dt>{t("marketing.language")}</dt>
              <dd>{languageName(s.locale)}</dd>
              <dt>{t("marketing.market")}</dt>
              <dd>{marketName(s.market_id)}</dd>
              <dt>{t("marketing.consentHow")}</dt>
              <dd>{sourceName(s.source)}</dd>
              <dt>{t("marketing.consentVersion")}</dt>
              <dd>{s.text_version}</dd>
            </dl>
          </Dialog>
        )}
      </Show>

      <ConfirmDialog
        open={leaving() !== null}
        onOpenChange={(o) => !o && setLeaving(null)}
        title={t("marketing.unsubscribeTitle", { email: leaving()?.email ?? "" })}
        description={t("marketing.unsubscribeDesc")}
        confirmLabel={t("marketing.unsubscribe")}
        cancelLabel={t("common.cancel")}
        danger
        pending={unsubscribe.isPending}
        onConfirm={() => {
          const s = leaving();
          if (s) unsubscribe.mutate(s.id);
        }}
      />
    </>
  );
}
