import {
  Badge,
  Button,
  Card,
  Collapse,
  EmptyState,
  linkClass,
  showToast,
  Tabs,
  TextField,
  type Tone,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createInfiniteQuery, createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { Picture } from "../components/order/shared.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { errorMessage, formatDate, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";

type Review = Schemas["Review"];
type Status = Schemas["ReviewStatus"];
const VIEWS = ["pending", "published", "rejected", "hidden", "all"] as const;
type View = (typeof VIEWS)[number];
const tone: Record<Status, Tone> = {
  pending: "warning",
  published: "success",
  rejected: "neutral",
  hidden: "neutral",
};
/** Moderation actions a review offers in each state (the API enforces the same table). */
const actions: Record<Status, Status[]> = {
  pending: ["published", "rejected"],
  published: ["hidden"],
  rejected: ["published"],
  hidden: ["published"],
};
const actionLabel: Record<Status, "reviews.publish" | "reviews.reject" | "reviews.hide"> = {
  pending: "reviews.publish",
  published: "reviews.publish",
  rejected: "reviews.reject",
  hidden: "reviews.hide",
};
const doneLabel: Record<Status, "reviews.published" | "reviews.rejected" | "reviews.hidden"> = {
  pending: "reviews.published",
  published: "reviews.published",
  rejected: "reviews.rejected",
  hidden: "reviews.hidden",
};

export default function Reviews() {
  const qc = useQueryClient();
  const [view, setView] = createSignal<View>("pending");
  const [replyDrafts, setReplyDrafts] = createSignal<Record<string, string | undefined>>({});
  const status = () => {
    const v = view();
    return v === "all" ? undefined : v;
  };

  const list = createInfiniteQuery(() => ({
    queryKey: tenantKey("reviews", view()),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/reviews", {
          params: {
            header: tenantHeader(),
            query: { status: status(), limit: 50, cursor: pageParam },
          },
        }),
      ),
    refetchOnMount: "always",
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  }));
  const rows = () => list.data?.pages.flatMap((p) => p.items) ?? [];
  const toastError = (err: unknown) =>
    showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });

  const moderate = createMutation(() => ({
    mutationFn: (v: { id: string; status: Status }) =>
      unwrap(
        api.PUT("/admin/v1/reviews/{id}/status", {
          params: { header: tenantHeader(), path: { id: v.id } },
          body: { status: v.status },
        }),
      ),
    onSuccess: async (r) => {
      await qc.invalidateQueries({ queryKey: tenantKey("reviews") });
      showToast({ title: t(doneLabel[r.status]), closeLabel: t("common.close") });
    },
    onError: toastError,
  }));

  const reviews = () => (
    <QueryState query={list}>
      {() => (
        <Show
          when={rows().length > 0}
          fallback={
            <EmptyState
              icon={view() === "pending" ? "check-circle" : "bullhorn"}
              title={t(`reviews.none.${view()}`)}
              description={t("reviews.noneDesc")}
              action={
                <A class={linkClass} href="/marketing/flows">
                  {t("reviews.invites")}
                </A>
              }
            />
          }
        >
          <Card
            padding="none"
            footer={
              list.hasNextPage ? (
                <Button loading={list.isFetchingNextPage} onClick={() => void list.fetchNextPage()}>
                  {t("common.loadMore")}
                </Button>
              ) : undefined
            }
          >
            <ul class="divide-y divide-border">
              <For each={rows()}>
                {(r) => (
                  <ReviewCard
                    review={r}
                    showStatus={view() === "all"}
                    reply={replyDrafts()[r.id]}
                    onReply={(text) => setReplyDrafts({ ...replyDrafts(), [r.id]: text })}
                    busy={moderate.isPending && moderate.variables?.id === r.id}
                    onModerate={(s) => moderate.mutate({ id: r.id, status: s })}
                    onError={toastError}
                  />
                )}
              </For>
            </ul>
          </Card>
        </Show>
      )}
    </QueryState>
  );

  return (
    <>
      <PageHeader title={t("reviews.title")} description={t("reviews.description")} />
      <Collapse class="mb-2" summary={t("reviews.rules")}>
        <p class="max-w-prose pb-2 text-sm text-muted-foreground">{t("reviews.policy")}</p>
      </Collapse>
      <Tabs
        label={t("reviews.view")}
        value={view()}
        onChange={(v) => setView(VIEWS.find((x) => x === v) ?? "pending")}
        items={VIEWS.map((value) => ({
          value,
          label: t(`reviews.views.${value}`),
          content: reviews,
        }))}
      />
    </>
  );
}

function ReviewCard(props: {
  review: Review;
  showStatus: boolean;
  reply: string | undefined;
  onReply: (text: string | undefined) => void;
  busy: boolean;
  onModerate: (s: Status) => void;
  onError: (err: unknown) => void;
}) {
  const qc = useQueryClient();
  const r = () => props.review;
  const replying = () => props.reply !== undefined;
  const saveReply = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.PUT("/admin/v1/reviews/{id}/reply", {
          params: { header: tenantHeader(), path: { id: r().id } },
          body: { reply: props.reply?.trim() || null },
        }),
      ),
    onSuccess: async () => {
      props.onReply(undefined);
      await qc.invalidateQueries({ queryKey: tenantKey("reviews") });
      showToast({ title: t("reviews.replySaved"), closeLabel: t("common.close") });
    },
    onError: props.onError,
  }));

  const name = () => r().title || r().customer_name;

  return (
    <li>
      <article aria-labelledby={`review-${r().id}`} class="grid gap-3 p-4 text-sm">
        <div class="flex flex-wrap items-start justify-between gap-x-6 gap-y-3">
          <div class="flex min-w-0 flex-1 basis-80 gap-3">
            <Picture image={r().product_image} />
            <div class="grid min-w-0 gap-1.5">
              <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
                <span
                  role="img"
                  aria-label={t("reviews.rating", { n: String(r().rating) })}
                  class="tracking-wider text-warning-600"
                >
                  {"★".repeat(r().rating)}
                  <span class="text-faint-foreground">{"☆".repeat(5 - r().rating)}</span>
                </span>
                <A href={`/products/${r().product_id}`} class={linkClass}>
                  {r().product_name}
                </A>
                <Show when={props.showStatus}>
                  <Badge tone={tone[r().status]}>{t(`reviews.status_${r().status}`)}</Badge>
                </Show>
              </div>
              <h2
                id={`review-${r().id}`}
                class={r().title ? "text-base font-semibold text-heading" : "sr-only"}
              >
                {name()}
              </h2>
              <p class="max-w-prose break-words whitespace-pre-line" lang={r().locale}>
                {r().body}
              </p>
              <p class="flex flex-wrap items-center gap-x-3 gap-y-1 text-muted-foreground">
                <span>
                  {r().customer_name} · {formatDate(r().created_at)}
                </span>
                <Show when={r().order_id && r().order_number}>
                  <A href={`/orders/${r().order_id}`} class={linkClass}>
                    {t("reviews.order", { n: String(r().order_number) })}
                  </A>
                </Show>
                <Show when={r().verified}>
                  <span>{t("reviews.verified")}</span>
                </Show>
              </p>
            </div>
          </div>
          <div class="flex flex-wrap gap-2">
            <For each={actions[r().status]}>
              {(to) => (
                <Button
                  variant={to === "published" ? "confirm" : "default"}
                  category={to === "published" ? "secondary" : "primary"}
                  loading={props.busy}
                  onClick={() => props.onModerate(to)}
                >
                  {t(actionLabel[to])}
                  <span class="sr-only">: {name()}</span>
                </Button>
              )}
            </For>
            <Show when={!replying()}>
              <Button category="tertiary" onClick={() => props.onReply(r().reply ?? "")}>
                {r().reply ? t("reviews.editAnswer") : t("reviews.answer")}
                <span class="sr-only">: {name()}</span>
              </Button>
            </Show>
          </div>
        </div>
        <Show when={!replying() && r().reply}>
          {(text) => (
            <div class="max-w-prose border-l-2 border-border-strong pl-3 @xl:ml-13">
              <p class="font-semibold text-heading">{t("reviews.yourReply")}</p>
              <p class="break-words whitespace-pre-line">{text()}</p>
              <Show when={r().status !== "published"}>
                <p class="text-muted-foreground">{t("reviews.replyWaits")}</p>
              </Show>
            </div>
          )}
        </Show>
        <Show when={replying()}>
          <form
            class="flex max-w-2xl flex-col gap-2 @xl:ml-13"
            onSubmit={(e) => {
              e.preventDefault();
              saveReply.mutate();
            }}
          >
            <TextField
              label={t("reviews.reply")}
              description={[
                r().status !== "published" && t("reviews.replyWaits"),
                t("reviews.replyHint"),
              ]
                .filter(Boolean)
                .join(" ")}
              value={props.reply ?? ""}
              onChange={(text) => props.onReply(text)}
              multiline
              rows={3}
              maxLength={2000}
            />
            <div class="flex flex-wrap gap-2">
              <Button type="submit" variant="confirm" loading={saveReply.isPending}>
                {t("reviews.saveReply")}
              </Button>
              <Button onClick={() => props.onReply(undefined)}>{t("common.cancel")}</Button>
            </div>
          </form>
        </Show>
      </article>
    </li>
  );
}
