import {
  Alert,
  Badge,
  buttonClass,
  Card,
  ConfirmDialog,
  EmptyState,
  Icon,
  Menu,
  type Tone,
} from "@platform/ui";
import { A, useLocation, useNavigate } from "@solidjs/router";
import { createMutation } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { formatDate, formatDateTime, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { firstContent, refusal, useContentPages } from "../lib/content-api.ts";
import { type PageState, pageShopUrl, pageState } from "../lib/content-form.ts";
import { useMarkets } from "../lib/queries.ts";

type Page = Schemas["PageSummary"];

export const STATE_TONE: Record<PageState, Tone> = {
  draft: "neutral",
  scheduled: "info",
  published: "success",
};

const kindName = (p: Page) => {
  if (p.legal_type) return t(`content.${p.legal_type}`);
  return t(p.kind === "legal" ? "content.legalKind" : `content.${p.kind}`);
};

/** A page that nobody sees yet has no changes to tell apart from what shoppers see. */
function States(props: { state: PageState; changed: boolean | undefined }) {
  return (
    <span class="flex flex-wrap gap-1">
      <Badge tone={STATE_TONE[props.state]}>{t(`content.${props.state}`)}</Badge>
      <Show when={props.changed && props.state !== "draft"}>
        <Badge tone="info">{t("pageEditor.changesWait")}</Badge>
      </Show>
    </span>
  );
}

export default function ContentPages() {
  const location = useLocation();
  const navigate = useNavigate();
  const blog = () => location.pathname.startsWith("/content/blog");
  const base = () => (blog() ? "/content/blog" : "/content/pages");
  const pages = useContentPages();
  const markets = useMarkets();
  const [deleting, setDeleting] = createSignal<Page>();
  const [error, setError] = createSignal<string>();
  const remove = createMutation(() => ({
    mutationFn: (id: string) =>
      unwrap(
        api.DELETE("/admin/v1/pages/{id}", { params: { header: tenantHeader(), path: { id } } }),
      ),
    onSuccess: () => {
      setDeleting(undefined);
      void pages.refetch();
    },
    onError: (e: unknown) => {
      setDeleting(undefined);
      setError(refusal(e));
    },
  }));
  const newLink = () => (
    <A class={buttonClass({ variant: "confirm" })} href={`${base()}/new`}>
      <Icon name="plus" />
      {t(blog() ? "content.newPost" : "content.newPage")}
    </A>
  );
  const stateText = (p: Page) =>
    pageState(p) === "scheduled" && p.published_at
      ? t("content.scheduledFor", { date: formatDateTime(p.published_at) })
      : blog() && pageState(p) === "published" && p.published_at
        ? t("content.publishedOn", { date: formatDate(p.published_at) })
        : undefined;
  const wide = "hidden @2xl:table-cell";
  return (
    <>
      <PageHeader
        title={t(blog() ? "content.blog" : "content.pages")}
        description={t(blog() ? "content.blogLead" : "content.pagesLead")}
        actions={newLink()}
      />
      <Show when={error()}>
        <Alert tone="error" class="mb-4">
          {error()}
        </Alert>
      </Show>
      <QueryState query={pages}>
        {(data) => {
          const rows = () =>
            data.items.filter((p) => (blog() ? p.kind === "blog_post" : p.kind !== "blog_post"));
          const empty = () => (
            <EmptyState
              icon="document"
              title={t(blog() ? "content.emptyPosts" : "content.emptyPages")}
              description={t(blog() ? "content.emptyPostsDesc" : "content.emptyPagesDesc")}
              action={newLink()}
            />
          );
          return (
            <Show when={rows().length || !blog()} fallback={empty()}>
              <Card padding="none">
                <p class="border-b border-border bg-subtle px-4 sm:px-5 py-2 text-sm text-muted-foreground">
                  {plural(
                    blog() ? "content.postCount" : "content.pageCount",
                    rows().length + (blog() ? 0 : 1),
                  )}
                </p>
                <table class={tableClass} aria-label={t(blog() ? "content.blog" : "content.pages")}>
                  <thead>
                    <tr>
                      <Th>{t("content.title")}</Th>
                      <Show when={!blog()}>
                        <Th class={wide}>{t("content.kind")}</Th>
                      </Show>
                      <Th>{t("content.status")}</Th>
                      <Th class={`${wide} text-right`}>{t("content.updated")}</Th>
                      <Th srOnly>{t("common.actions")}</Th>
                    </tr>
                  </thead>
                  <tbody>
                    <Show when={!blog()}>
                      <tr class="relative hover:bg-subtle">
                        <td class={tdClass}>
                          <A
                            class="font-semibold text-heading after:absolute after:inset-0 hover:text-accent-700 hover:underline"
                            href="/home-page"
                          >
                            {t("homePage.pageTitle")}
                          </A>
                        </td>
                        <td class={`${tdClass} ${wide}`}>{t("content.homeKind")}</td>
                        <td class={tdClass}>
                          <States state="published" changed={data.home?.unpublished_changes} />
                        </td>
                        <td
                          class={`${tdClass} ${wide} text-right whitespace-nowrap text-muted-foreground`}
                        >
                          <Show when={data.home?.updated_at}>{(at) => formatDateTime(at())}</Show>
                        </td>
                        <td class={tdClass} />
                      </tr>
                    </Show>
                    <For each={rows()}>
                      {(p) => {
                        const title = firstContent(p.title);
                        return (
                          <tr class="relative hover:bg-subtle">
                            <td class={tdClass}>
                              <A
                                class="font-semibold text-heading wrap-anywhere after:absolute after:inset-0 hover:text-accent-700 hover:underline"
                                href={`${base()}/${p.id}`}
                              >
                                {title}
                              </A>
                              <span class="block text-xs text-muted-foreground @2xl:hidden">
                                <Show when={!blog()}>
                                  {kindName(p)}
                                  {" · "}
                                </Show>
                                <span class="figures">
                                  {t("content.updatedOn", { date: formatDate(p.updated_at) })}
                                </span>
                              </span>
                            </td>
                            <Show when={!blog()}>
                              <td class={`${tdClass} ${wide}`}>{kindName(p)}</td>
                            </Show>
                            <td class={tdClass}>
                              <States state={pageState(p)} changed={p.unpublished_changes} />
                              <Show when={stateText(p)}>
                                <span class="figures block text-xs text-muted-foreground">
                                  {stateText(p)}
                                </span>
                              </Show>
                            </td>
                            <td
                              class={`${tdClass} ${wide} text-right whitespace-nowrap text-muted-foreground`}
                            >
                              {formatDateTime(p.updated_at)}
                            </td>
                            <td class={`${tdClass} relative z-10 w-10 pl-0 text-right`}>
                              <Menu
                                triggerLabel={`${t("common.actions")}: ${title}`}
                                trigger={<Icon name="ellipsis_v" />}
                                triggerClass={buttonClass({
                                  category: "tertiary",
                                  size: "small",
                                  iconOnly: true,
                                })}
                                items={[
                                  {
                                    label: t("common.edit"),
                                    icon: "pencil",
                                    onSelect: () => navigate(`${base()}/${p.id}`),
                                  },
                                  ...(pageShopUrl(p, markets.data)
                                    ? [
                                        {
                                          label: t("content.viewInShop"),
                                          icon: "external-link" as const,
                                          onSelect: () =>
                                            window.open(
                                              pageShopUrl(p, markets.data),
                                              "_blank",
                                              "noopener",
                                            ),
                                        },
                                      ]
                                    : []),
                                  {
                                    label: t("common.delete"),
                                    icon: "remove",
                                    danger: true,
                                    separatorBefore: true,
                                    onSelect: () => setDeleting(p),
                                  },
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
              <Show when={rows().length === 0}>{empty()}</Show>
            </Show>
          );
        }}
      </QueryState>
      <ConfirmDialog
        open={!!deleting()}
        onOpenChange={(v) => !v && setDeleting(undefined)}
        title={t("content.deletePage", { title: firstContent(deleting()?.title ?? {}) })}
        description={t("content.deletePageDesc")}
        confirmLabel={t("common.delete")}
        cancelLabel={t("common.cancel")}
        danger
        pending={remove.isPending}
        onConfirm={() => {
          const p = deleting();
          if (p) remove.mutate(p.id);
        }}
      />
    </>
  );
}
