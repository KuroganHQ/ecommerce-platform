import { Alert, Button, buttonClass, Card, EmptyState, linkClass, showToast } from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { formatDateTime, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { contentError } from "../lib/content-api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useMarkets } from "../lib/queries.ts";

const CHANNELS = { google: "Google Merchant", heureka: "Heureka", zbozi: "Zboží" };
export default function ExportFeeds() {
  const query = createQuery(() => ({
    queryKey: tenantKey("feeds"),
    queryFn: () => unwrap(api.GET("/admin/v1/feeds", { params: { header: tenantHeader() } })),
  }));
  const [error, setError] = createSignal<string>();
  const { can } = useMembership();
  const regenerate = createMutation(() => ({
    mutationFn: () =>
      unwrap(api.POST("/admin/v1/feeds/regenerate", { params: { header: tenantHeader() } })),
    onSuccess: () => {
      setError(undefined);
      void query.refetch();
      showToast({ title: t("content.queued"), closeLabel: t("common.close") });
    },
    onError: (e: unknown) => setError(contentError(e)),
  }));
  const markets = useMarkets();
  const market = (code: string) =>
    markets.data?.items.find((m) => m.code === code)?.name ?? code.toUpperCase();
  const updated = (f: Schemas["FeedFile"]) =>
    f.generated_at ? formatDateTime(f.generated_at) : t("content.notGenerated");
  const wide = "hidden @2xl:table-cell";
  const copy = async (url: string) => {
    try {
      await navigator.clipboard.writeText(url);
      showToast({ title: t("content.copied"), closeLabel: t("common.close") });
    } catch (e) {
      setError(contentError(e));
    }
  };
  return (
    <>
      <PageHeader
        title={t("content.feeds")}
        description={t("content.feedsDesc")}
        actions={
          <Show when={can("admin") && query.data?.items.length}>
            <Button icon="retry" loading={regenerate.isPending} onClick={() => regenerate.mutate()}>
              {t("content.regenerate")}
            </Button>
          </Show>
        }
      />
      <Show when={error()}>
        <Alert tone="error" class="mb-4">
          {error()}
        </Alert>
      </Show>
      <QueryState query={query}>
        {(data) => (
          <Show
            when={data.items.length}
            fallback={
              <EmptyState
                icon="export"
                title={t("content.noFeeds")}
                description={t("content.noFeedsDesc")}
                action={
                  <A class={buttonClass()} href="/markets">
                    {t("content.openMarkets")}
                  </A>
                }
              />
            }
          >
            <Card padding="none">
              <table class={tableClass} aria-label={t("content.feeds")}>
                <thead>
                  <tr>
                    <Th>{t("content.channel")}</Th>
                    <Th class={wide}>{t("content.url")}</Th>
                    <Th class={`text-right ${wide}`}>{t("content.feedProducts")}</Th>
                    <Th class={wide}>{t("content.generated")}</Th>
                    <Th srOnly>{t("common.actions")}</Th>
                  </tr>
                </thead>
                <For each={[...new Set(data.items.map((f) => f.market_code))]}>
                  {(code) => (
                    <tbody>
                      <tr>
                        <th
                          scope="rowgroup"
                          colspan="5"
                          class={`${tdClass} bg-subtle text-left font-semibold text-heading`}
                        >
                          {market(code)}
                        </th>
                      </tr>
                      <For each={data.items.filter((f) => f.market_code === code)}>
                        {(f) => (
                          <tr>
                            <td class={tdClass}>
                              <p class="font-semibold text-heading">{CHANNELS[f.channel]}</p>
                              <div class="figures text-xs text-muted-foreground @2xl:hidden">
                                <Show when={f.items != null}>
                                  <p>{plural("content.feedItems", f.items ?? 0)}</p>
                                </Show>
                                <p>{updated(f)}</p>
                                <Show when={f.url}>
                                  {(url) => (
                                    <a
                                      href={url()}
                                      class={linkClass}
                                      target="_blank"
                                      rel="noreferrer"
                                    >
                                      {t("content.openFeed")}
                                      <span class="sr-only">
                                        : {CHANNELS[f.channel]}, {market(f.market_code)}
                                      </span>
                                    </a>
                                  )}
                                </Show>
                              </div>
                            </td>
                            <td class={`${tdClass} max-w-0 w-1/2 ${wide}`}>
                              <Show
                                when={f.url}
                                fallback={
                                  <span class="text-muted-foreground">{t("content.noDomain")}</span>
                                }
                              >
                                {(url) => (
                                  <a
                                    href={url()}
                                    class={`block truncate ${linkClass}`}
                                    target="_blank"
                                    rel="noreferrer"
                                  >
                                    {url().replace(/^https?:\/\//, "")}
                                  </a>
                                )}
                              </Show>
                            </td>
                            <td class={`${tdClass} figures text-right ${wide}`}>
                              {f.items ?? "—"}
                            </td>
                            <td
                              class={`${tdClass} whitespace-nowrap text-muted-foreground ${wide}`}
                            >
                              {updated(f)}
                            </td>
                            <td class={`${tdClass} text-right`}>
                              <Show
                                when={f.url}
                                fallback={
                                  <span class="text-xs text-muted-foreground @2xl:hidden">
                                    {t("content.noDomain")}
                                  </span>
                                }
                              >
                                {(url) => (
                                  <Button
                                    iconOnly
                                    category="tertiary"
                                    icon="copy"
                                    aria-label={`${t("content.copy")}: ${CHANNELS[f.channel]}, ${market(f.market_code)}`}
                                    onClick={() => void copy(url())}
                                  />
                                )}
                              </Show>
                            </td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  )}
                </For>
              </table>
            </Card>
          </Show>
        )}
      </QueryState>
    </>
  );
}
