import type { paths } from "@platform/admin-client";
import {
  Button,
  Card,
  Collapse,
  Dialog,
  EmptyState,
  linkClass,
  PermissionDenied,
  SelectField,
} from "@platform/ui";
import { A, useSearchParams } from "@solidjs/router";
import { createInfiniteQuery, createQuery } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { formatDateTime, type TextKey, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { actorName, sentence } from "../lib/audit.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { claims } from "../lib/session.ts";

type Entry = Schemas["AuditEntry"];
type Area = NonNullable<
  NonNullable<paths["/admin/v1/audit-log"]["get"]["parameters"]["query"]>["area"]
>;

const AREAS: Record<Area, TextKey> = {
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
const isArea = (v: unknown): v is Area => typeof v === "string" && v in AREAS;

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
  const [params, setParams] = useSearchParams();
  const [open, setOpen] = createSignal<Entry>();
  const who = () => (typeof params.who === "string" ? params.who : "");
  const area = () => [params.area].find(isArea);
  const filtered = () => who() !== "" || area() !== undefined;

  const staff = createQuery(() => ({
    queryKey: tenantKey("staff"),
    queryFn: () => unwrap(api.GET("/admin/v1/staff", { params: { header: tenantHeader() } })),
    enabled: can("admin"),
  }));
  const log = createInfiniteQuery(() => ({
    queryKey: tenantKey("audit-log", who(), area()),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/audit-log", {
          params: {
            header: tenantHeader(),
            query: { limit: 50, cursor: pageParam, actor: who() || undefined, area: area() },
          },
        }),
      ),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
    enabled: can("admin"),
  }));
  const rows = () => log.data?.pages.flatMap((p) => p.items) ?? [];
  const actor = (e: Entry) => actorName(e, claims()?.sub);
  const people = () => [
    { value: "", label: t("audit.everyone") },
    ...(staff.data?.items ?? []).map((m) => ({
      value: m.user_id,
      label: m.user_id === claims()?.sub ? `${m.email} (${t("staff.you")})` : m.email,
    })),
    { value: "platform", label: t("audit.platform") },
  ];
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
        <div class="mb-4 flex flex-wrap items-center gap-2">
          <SelectField
            hideLabel
            class="min-w-40 flex-1 sm:max-w-72"
            label={t("audit.actor")}
            value={who()}
            options={people()}
            onChange={(v) => setParams({ who: v || undefined })}
          />
          <SelectField
            hideLabel
            class="min-w-40 flex-1 sm:max-w-56"
            label={t("audit.area")}
            value={area() ?? ""}
            options={[
              { value: "", label: t("audit.allAreas") },
              ...Object.entries(AREAS).map(([value, label]) => ({ value, label: t(label) })),
            ]}
            onChange={(v) => setParams({ area: v || undefined })}
          />
          <Show when={filtered()}>
            <Button
              category="tertiary"
              onClick={() => setParams({ who: undefined, area: undefined })}
            >
              {t("audit.clearFilters")}
            </Button>
          </Show>
        </div>
        <QueryState query={log}>
          {() => (
            <Show
              when={rows().length > 0}
              fallback={
                <EmptyState
                  icon={filtered() ? "search" : "list-task"}
                  title={filtered() ? t("audit.noMatches") : t("audit.emptyTitle")}
                  description={filtered() ? undefined : t("audit.emptyDesc")}
                />
              }
            >
              <Card
                padding="none"
                footer={
                  log.hasNextPage ? (
                    <Button
                      loading={log.isFetchingNextPage}
                      onClick={() => void log.fetchNextPage()}
                    >
                      {t("common.loadMore")}
                    </Button>
                  ) : undefined
                }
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
                    <For each={rows()}>
                      {(e) => (
                        <tr class="hover:bg-subtle">
                          <td class={tdClass}>
                            <Sentence entry={e} />
                            <p class="figures mt-0.5 text-xs text-muted-foreground @2xl:hidden">
                              <span class="wrap-anywhere">{actor(e)}</span> · {formatDateTime(e.at)}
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
              </Card>
            </Show>
          )}
        </QueryState>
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
