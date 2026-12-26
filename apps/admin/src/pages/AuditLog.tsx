import {
  Button,
  Collapse,
  Dialog,
  EmptyState,
  type FilterField,
  linkClass,
  PermissionDenied,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createQuery } from "@tanstack/solid-query";
import { createMemo, createSignal, For, Show } from "solid-js";
import { createFilteredList, FilteredList } from "../components/FilteredList.tsx";
import { daysField, optionsField } from "../components/filter-fields.tsx";
import { PageHeader, Th, tableClass, tdClass } from "../components/Page.tsx";
import { formatDateTime, locale, plural, type TextKey, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { actorName, peopleOptions, sentence } from "../lib/audit.ts";
import { AREAS, logAsked, logFilter } from "../lib/log-filter.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { claims } from "../lib/session.ts";

type Entry = Schemas["AuditEntry"];
const AREA_NAMES: Record<Schemas["AuditArea"], TextKey> = {
  orders: "orders.title",
  products: "nav.products",
  customers: "customers.title",
  marketing: "nav.marketing",
  discounts: "nav.discounts",
  store: "nav.onlineStore",
  analytics: "nav.analytics",
  settings: "nav.settings",
  team: "nav.staff",
  data: "audit.data",
  assistant: "nav.topics.assistant",
};

function Sentence(props: { entry: Entry }) {
  const s = () => sentence(props.entry);
  const link = (label: string, href: string | undefined) => (
    <Show when={href} fallback={<strong class="font-semibold text-heading">{label}</strong>}>
      {(to) => (
        <A href={to()} class={`font-semibold ${linkClass}`}>
          {label}
        </A>
      )}
    </Show>
  );
  return (
    <span class="wrap-anywhere">
      <Show when={s().record} fallback={link(s().did, s().href)}>
        {(record) => (
          <>
            {s().did} {link(record(), s().href)}
          </>
        )}
      </Show>
      <Show when={s().detail}>
        {(detail) => <span class="figures text-muted-foreground"> · {detail()}</span>}
      </Show>
    </span>
  );
}

export default function AuditLog() {
  const { can } = useMembership();
  const [open, setOpen] = createSignal<Entry>();
  const everyone = createQuery(() => ({
    queryKey: tenantKey("audit-log-people"),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/audit-log", {
          params: { header: tenantHeader(), query: { limit: 1, with_people: true } },
        }),
      ),
    enabled: can("admin"),
  }));
  const list = createFilteredList({
    name: "audit-log",
    read: logFilter,
    load: (filter, cursor) =>
      unwrap(
        api.GET("/admin/v1/audit-log", {
          params: { header: tenantHeader(), query: { ...logAsked(filter), limit: 50, cursor } },
        }),
      ),
  });
  const { filter, change } = list;
  const people = createMemo(() => peopleOptions(everyone.data?.people ?? [], claims()?.sub));
  const fields: readonly FilterField[] = [
    optionsField(
      { id: "who", label: "audit.actor" },
      people,
      () => filter().who,
      (who) => change({ who }),
    ),
    optionsField(
      { id: "area", label: "audit.area" },
      () => AREAS.map((value) => ({ value, label: t(AREA_NAMES[value]) })),
      () => filter().area,
      (area) => change({ area }),
    ),
    daysField(
      { id: "day", label: "audit.day" },
      () => [filter().from, filter().to],
      (from, to) => change({ from, to }),
    ),
  ];
  const actor = (e: Entry) => actorName(e, claims()?.sub);
  const wide = "hidden @2xl:table-cell";

  return (
    <>
      <PageHeader title={t("audit.title")} description={t("audit.description")} />
      <Show
        when={can("admin")}
        fallback={
          <PermissionDenied
            title={t("common.forbiddenTitle")}
            description={t("common.forbiddenDesc")}
          />
        }
      >
        <FilteredList
          list={list}
          search={t("audit.search")}
          fields={fields}
          total={list.first()?.total}
          count={(n) => plural("audit.count", n)}
          file="activity-log.csv"
          save={() =>
            api.POST("/admin/v1/audit-log/export", {
              params: { header: tenantHeader() },
              body: { locale: locale(), filter: logAsked(filter()) },
              parseAs: "blob",
            })
          }
          empty={
            <EmptyState
              icon="list-task"
              title={t("audit.emptyTitle")}
              description={t("audit.emptyDesc")}
            />
          }
          noMatch={{
            title: t("audit.noMatches"),
            description: filter().q ? t("audit.noMatchesDesc") : undefined,
          }}
        >
          <table class={tableClass} aria-label={t("audit.title")}>
            <thead>
              <tr>
                <Th>{t("audit.what")}</Th>
                <Th class={wide}>{t("audit.actor")}</Th>
                <Th class={wide}>{t("audit.time")}</Th>
                <Th srOnly>{t("common.actions")}</Th>
              </tr>
            </thead>
            <tbody>
              <For each={list.rows()}>
                {(e) => (
                  <tr class="hover:bg-subtle">
                    <td class={tdClass}>
                      <Sentence entry={e} />
                      <p class="figures mt-0.5 flex flex-wrap gap-x-3 text-xs text-muted-foreground @2xl:hidden">
                        <span class="wrap-anywhere">{actor(e)}</span>
                        <span class="whitespace-nowrap">{formatDateTime(e.at)}</span>
                      </p>
                    </td>
                    <td class={`${tdClass} wrap-anywhere ${wide}`}>{actor(e)}</td>
                    <td
                      class={`${tdClass} figures whitespace-nowrap text-muted-foreground ${wide}`}
                    >
                      {formatDateTime(e.at)}
                    </td>
                    <td class={`${tdClass} text-right`}>
                      <Button category="tertiary" size="small" onClick={() => setOpen(e)}>
                        {t("audit.details")}
                        <span class="sr-only">
                          : {sentence(e).did} {sentence(e).record}
                        </span>
                      </Button>
                    </td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </FilteredList>
      </Show>

      <Dialog
        open={open() !== undefined}
        onOpenChange={(o) => !o && setOpen(undefined)}
        title={t("audit.details")}
        closeLabel={t("common.close")}
      >
        <Show when={open()}>
          {(e) => (
            <div class="flex flex-col gap-4 text-sm">
              <p>
                <Sentence entry={e()} />
              </p>
              <dl class="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-2 [&_dt]:text-muted-foreground">
                <dt>{t("audit.actor")}</dt>
                <dd class="wrap-anywhere">{actor(e())}</dd>
                <dt>{t("audit.time")}</dt>
                <dd class="figures">{formatDateTime(e().at)}</dd>
              </dl>
              <Collapse summary={t("audit.technical")}>
                <dl class="grid gap-3 [&_dd]:font-mono [&_dd]:text-xs [&_dt]:text-muted-foreground">
                  <div>
                    <dt>{t("audit.actionName")}</dt>
                    <dd>{e().action}</dd>
                  </div>
                  <div>
                    <dt>{t("audit.recordId")}</dt>
                    <dd class="break-all">
                      {e().entity} {e().entity_id}
                    </dd>
                  </div>
                  <div>
                    <dt>{t("audit.actorId")}</dt>
                    <dd class="break-all">{e().actor}</dd>
                  </div>
                  <div>
                    <dt>{t("audit.changes")}</dt>
                    <dd>
                      <pre
                        tabindex="0"
                        class="max-h-64 overflow-auto rounded-md border border-border bg-subtle p-2"
                      >
                        {JSON.stringify(e().diff, null, 2)}
                      </pre>
                    </dd>
                  </div>
                </dl>
              </Collapse>
            </div>
          )}
        </Show>
      </Dialog>
    </>
  );
}
