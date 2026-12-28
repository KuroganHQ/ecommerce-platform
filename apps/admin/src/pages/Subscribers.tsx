import {
  Badge,
  Button,
  Collapse,
  ConfirmDialog,
  Dialog,
  EmptyState,
  type FilterField,
  linkClass,
  showToast,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { createFilteredList, FilteredList } from "../components/FilteredList.tsx";
import {
  daysField,
  languageField,
  marketField,
  optionsField,
} from "../components/filter-fields.tsx";
import { PageHeader, Th, tableClass, tdClass } from "../components/Page.tsx";
import { RowMenu, rowTitleClass } from "../components/Row.tsx";
import {
  errorMessage,
  formatDate,
  formatDateTime,
  languageName,
  locale,
  plural,
  t,
} from "../i18n/index.ts";
import { formatNumber } from "../lib/analytics.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { subscriberTone } from "../lib/marketing.ts";
import { tenantKey } from "../lib/me.ts";
import { SUBSCRIBER_SOURCES, SUBSCRIBER_STATUSES, subscriberFilter } from "../lib/people-filter.ts";
import { useMarkets } from "../lib/queries.ts";

type Subscriber = Schemas["Subscriber"];
const sourceName = (code: string) => {
  const known = SUBSCRIBER_SOURCES.find((s) => s === code);
  return known ? t(`marketing.source_${known}`) : code;
};

export default function Subscribers() {
  const qc = useQueryClient();
  const markets = useMarkets();
  const [leaving, setLeaving] = createSignal<Subscriber | null>(null);
  const [record, setRecord] = createSignal<Subscriber>();

  const list = createFilteredList({
    name: "subscribers",
    read: subscriberFilter,
    load: (filter, cursor) =>
      unwrap(
        api.GET("/admin/v1/subscribers", {
          params: { header: tenantHeader(), query: { ...filter, limit: 50, cursor } },
        }),
      ),
  });
  const { filter, change } = list;
  const fields: readonly FilterField[] = [
    optionsField(
      { id: "status", label: "marketing.status" },
      () => SUBSCRIBER_STATUSES.map((s) => ({ value: s, label: t(`marketing.status_${s}`) })),
      () => filter().status,
      (status) => change({ status }),
    ),
    daysField(
      { id: "confirmed", label: "marketing.confirmedFilter" },
      () => [filter().confirmed_from, filter().confirmed_to],
      (confirmed_from, confirmed_to) => change({ confirmed_from, confirmed_to }),
    ),
    optionsField(
      { id: "source", label: "marketing.sourceLabel" },
      () => SUBSCRIBER_SOURCES.map((s) => ({ value: s, label: t(`marketing.source_${s}`) })),
      () => filter().source,
      (source) => change({ source }),
    ),
    languageField(
      () => filter().locale,
      (locale) => change({ locale }),
    ),
    marketField(
      () => filter().market_id,
      (market_id) => change({ market_id }),
    ),
  ];
  const counts = () => list.first()?.by_status ?? {};
  const marketName = (id: string) => markets.data?.items.find((m) => m.id === id)?.name ?? "";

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

  return (
    <>
      <PageHeader title={t("marketing.subscribers")} description={t("marketing.subscribersDesc")} />
      <FilteredList
        list={list}
        search={t("marketing.searchEmail")}
        fields={fields}
        total={list.first()?.total}
        count={(n) => plural("marketing.count", n)}
        summary={
          <Show when={!filter().status}>
            {": "}
            <For each={SUBSCRIBER_STATUSES.filter((s) => counts()[s])}>
              {(s, i) => (
                <>
                  {i() > 0 && ", "}
                  <button type="button" class={linkClass} onClick={() => change({ status: [s] })}>
                    {t(`marketing.status_${s}`).toLocaleLowerCase()}{" "}
                    {formatNumber(counts()[s] ?? 0, locale())}
                  </button>
                </>
              )}
            </For>
          </Show>
        }
        file="subscribers.csv"
        save={() =>
          api.POST("/admin/v1/subscribers/export", {
            params: { header: tenantHeader() },
            body: { locale: locale(), filter: filter() },
            parseAs: "blob",
          })
        }
        empty={
          <EmptyState
            icon="mail"
            title={t("marketing.noSubscribers")}
            description={t("marketing.noSubscribersDesc")}
          />
        }
        noMatch={{ title: t("marketing.noMatch"), description: t("marketing.noMatchDesc") }}
      >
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
            <For each={list.rows()}>
              {(s) => {
                const badge = () => (
                  <Badge tone={subscriberTone[s.status]}>{t(`marketing.status_${s.status}`)}</Badge>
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
                          <span class="wrap-anywhere font-semibold text-heading">{s.email}</span>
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
      </FilteredList>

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
