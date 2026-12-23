import {
  Badge,
  Button,
  Card,
  ConfirmDialog,
  EmptyState,
  SearchBox,
  SelectField,
  showToast,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createInfiniteQuery, createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { RowMenu, rowTitleClass } from "../components/Row.tsx";
import { errorMessage, formatDate, LOCALES, languageName, plural, t } from "../i18n/index.ts";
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
  const marketName = (id: string) => markets.data?.items.find((m) => m.id === id)?.name ?? "";
  const filtered = () => Object.values(filters()).some(Boolean);
  const clear = () => {
    setQ("");
    setStatus("");
    setLocale("");
    setMarket("");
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
            <Button icon="export" loading={exporting()} onClick={() => void exportCsv()}>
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
        {(data) => (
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
                class="border-b border-border bg-subtle px-3 py-2 text-sm text-muted-foreground"
              >
                {plural("marketing.count", data.pages[0]?.total ?? 0)}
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
                            <Show when={open()}>
                              <RowMenu
                                name={s.email}
                                items={[
                                  {
                                    label: t("marketing.unsubscribe"),
                                    onSelect: () => setLeaving(s),
                                  },
                                ]}
                              />
                            </Show>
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
