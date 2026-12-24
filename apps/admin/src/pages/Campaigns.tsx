import {
  Badge,
  Button,
  Card,
  ConfirmDialog,
  EmptyState,
  SelectField,
  showToast,
} from "@platform/ui";
import { A, useNavigate } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { RowMenu, rowTitleClass } from "../components/Row.tsx";
import { errorMessage, formatDateTime, locale, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { campaignTone, resultsKnown } from "../lib/marketing.ts";
import { tenantKey } from "../lib/me.ts";
import { useSegments } from "../lib/queries.ts";

type Campaign = Schemas["Campaign"];
const STATUSES: Campaign["status"][] = ["draft", "scheduled", "sending", "sent", "cancelled"];

function campaignWhen(c: Campaign): string {
  const at =
    c.status === "scheduled"
      ? c.scheduled_at
      : c.status === "sent" || c.status === "cancelled"
        ? (c.finished_at ?? c.started_at)
        : c.started_at;
  return at ? formatDateTime(at) : "";
}

export const share = (part: number, whole: number) =>
  whole > 0
    ? new Intl.NumberFormat(locale(), { style: "percent" }).format(part / whole)
    : undefined;

export default function Campaigns() {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const segments = useSegments();
  const [deleting, setDeleting] = createSignal<Campaign | null>(null);
  const [status, setStatus] = createSignal<Campaign["status"]>();
  const shown = (items: Campaign[]) =>
    status() ? items.filter((c) => c.status === status()) : items;
  const list = createQuery(() => ({
    queryKey: tenantKey("campaigns"),
    queryFn: () => unwrap(api.GET("/admin/v1/campaigns", { params: { header: tenantHeader() } })),
    // Sending campaigns update their numbers as batches go out.
    refetchInterval: (query) =>
      query.state.data?.items.some((c) => c.status === "sending") ? 5000 : false,
  }));
  const segmentName = (id: string | null | undefined) =>
    id
      ? (segments.data?.items.find((s) => s.id === id)?.name ?? "—")
      : t("marketing.allSubscribers");

  const remove = createMutation(() => ({
    mutationFn: (id: string) =>
      unwrap(
        api.DELETE("/admin/v1/campaigns/{id}", {
          params: { header: tenantHeader(), path: { id } },
        }),
      ),
    onSuccess: async () => {
      setDeleting(null);
      await qc.invalidateQueries({ queryKey: tenantKey("campaigns") });
      showToast({ title: t("common.deleted"), closeLabel: t("common.close") });
    },
    onError: (err) => {
      setDeleting(null);
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
    },
  }));

  const newButton = () => (
    <Button variant="confirm" onClick={() => navigate("/marketing/campaigns/new")}>
      {t("marketing.newCampaign")}
    </Button>
  );

  return (
    <>
      <PageHeader
        title={t("marketing.campaigns")}
        description={t("marketing.campaignsDesc")}
        actions={newButton()}
      />
      <QueryState query={list}>
        {(data) => (
          <Show
            when={data.items.length > 0}
            fallback={
              <EmptyState
                icon="bullhorn"
                title={t("marketing.noCampaigns")}
                description={t("marketing.noCampaignsDesc")}
                action={newButton()}
              />
            }
          >
            <SelectField
              class="mb-4 @xl:w-60"
              hideLabel
              label={t("marketing.status")}
              value={status() ?? ""}
              options={[
                { value: "", label: t("marketing.allCampaigns") },
                ...STATUSES.map((value) => ({ value, label: t(`marketing.cstatus_${value}`) })),
              ]}
              onChange={(value) => setStatus(STATUSES.find((s) => s === value))}
            />
            <Show
              when={shown(data.items).length > 0}
              fallback={
                <EmptyState
                  icon="search"
                  title={t("marketing.noCampaignMatch")}
                  action={
                    <Button onClick={() => setStatus(undefined)}>
                      {t("marketing.clearFilters")}
                    </Button>
                  }
                />
              }
            >
              <Card padding="none">
                <table class={tableClass}>
                  <thead>
                    <tr>
                      <Th>{t("marketing.campaign")}</Th>
                      <Th class="hidden @2xl:table-cell">{t("marketing.status")}</Th>
                      <Th class="hidden text-right @2xl:table-cell">{t("marketing.stat_sent")}</Th>
                      <Th class="hidden text-right @2xl:table-cell">
                        {t("marketing.stat_clicked")}
                      </Th>
                      <Th srOnly>{t("common.actions")}</Th>
                    </tr>
                  </thead>
                  <tbody>
                    <For each={shown(data.items)}>
                      {(c) => {
                        const going = c.status === "sending" || c.stats.recipients > 0;
                        const finished = going || c.status === "sent" || c.status === "cancelled";
                        const badge = () => (
                          <Badge tone={campaignTone[c.status]}>
                            {t(`marketing.cstatus_${c.status}`)}
                          </Badge>
                        );
                        return (
                          <tr class="relative hover:bg-subtle">
                            <td class={tdClass}>
                              <A href={`/marketing/campaigns/${c.id}`} class={rowTitleClass}>
                                {c.name}
                              </A>
                              <p class="wrap-anywhere text-xs text-muted-foreground">
                                {t("marketing.to", { name: segmentName(c.segment_id) })}
                              </p>
                              <div class="mt-1 grid gap-1 text-xs text-muted-foreground @2xl:hidden">
                                <p class="flex flex-wrap items-center gap-x-2 gap-y-1">
                                  {badge()} {campaignWhen(c)}
                                </p>
                                <p class="figures">
                                  {finished
                                    ? t(
                                        c.status === "sending"
                                          ? "marketing.sendingSoFar"
                                          : resultsKnown(c.stats)
                                            ? "marketing.sentClicked"
                                            : "marketing.sentWaiting",
                                        {
                                          sent: c.stats.sent,
                                          clicked: c.stats.clicked,
                                          accepted: c.stats.accepted,
                                        },
                                      )
                                    : t("marketing.notSentYet")}
                                </p>
                              </div>
                            </td>
                            <td class={`${tdClass} hidden @2xl:table-cell`}>
                              {badge()}
                              <p class="figures mt-0.5 text-xs text-muted-foreground empty:hidden">
                                {campaignWhen(c)}
                              </p>
                            </td>
                            <Show
                              when={finished}
                              fallback={
                                <td
                                  colSpan={2}
                                  class={`${tdClass} hidden text-right text-muted-foreground @2xl:table-cell`}
                                >
                                  {t("marketing.notSentYet")}
                                </td>
                              }
                            >
                              <td
                                class={`${tdClass} figures hidden text-right font-semibold text-heading @2xl:table-cell`}
                              >
                                {c.status === "sending" ? c.stats.accepted : c.stats.sent}
                                <Show when={c.status === "sending"}>
                                  <p class="text-xs font-normal text-muted-foreground">
                                    {t("marketing.handedOverOf", { sent: c.stats.sent })}
                                  </p>
                                </Show>
                              </td>
                              <td class={`${tdClass} figures hidden text-right @2xl:table-cell`}>
                                <Show
                                  when={resultsKnown(c.stats)}
                                  fallback={
                                    <span class="text-muted-foreground">
                                      {t("marketing.waitingResults")}
                                    </span>
                                  }
                                >
                                  <span class="font-semibold text-heading">{c.stats.clicked}</span>
                                  <p class="text-xs text-muted-foreground">
                                    {share(c.stats.clicked, c.stats.sent)}
                                  </p>
                                </Show>
                              </td>
                            </Show>
                            <td class={`${tdClass} w-10 text-right @max-2xl:pl-0`}>
                              <Show when={c.status === "draft"}>
                                <RowMenu
                                  name={c.name}
                                  items={[
                                    {
                                      label: t("common.delete"),
                                      danger: true,
                                      onSelect: () => setDeleting(c),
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
          </Show>
        )}
      </QueryState>

      <ConfirmDialog
        open={deleting() !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        title={t("marketing.deleteCampaign", { name: deleting()?.name ?? "" })}
        description={t("marketing.deleteCampaignDesc")}
        confirmLabel={t("common.delete")}
        cancelLabel={t("common.cancel")}
        danger
        pending={remove.isPending}
        onConfirm={() => {
          const c = deleting();
          if (c) remove.mutate(c.id);
        }}
      />
    </>
  );
}
