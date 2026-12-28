import {
  Badge,
  Button,
  Collapse,
  EmptyState,
  type FilterField,
  linkClass,
  showToast,
  TextField,
  type Tone,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { createFilteredList, FilteredList } from "../components/FilteredList.tsx";
import { choiceField, daysField, optionsField } from "../components/filter-fields.tsx";
import { Picture } from "../components/order/shared.tsx";
import { PageHeader } from "../components/Page.tsx";
import { errorMessage, formatDate, locale, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { REVIEW_STATUSES, reviewFilter, reviewsAsked } from "../lib/promotion-filter.ts";

type Review = Schemas["Review"];
type Status = Schemas["ReviewStatus"];
const STARS = ["5", "4", "3", "2", "1"];
const VIEWS = [...REVIEW_STATUSES, "all" as const].map((value) => ({
  value,
  label: `reviews.views.${value}` as const,
  query: `status=${value}`,
}));
const tone: Record<Status, Tone> = {
  pending: "turn",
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
  const [replyDrafts, setReplyDrafts] = createSignal<Record<string, string | undefined>>({});
  const list = createFilteredList({
    name: "reviews",
    read: reviewFilter,
    load: (filter, cursor) =>
      unwrap(
        api.GET("/admin/v1/reviews", {
          params: { header: tenantHeader(), query: { ...reviewsAsked(filter), limit: 50, cursor } },
        }),
      ),
    refetchOnMount: "always",
  });
  const { filter, change } = list;
  const view = () => filter().status;
  const fields: readonly FilterField[] = [
    optionsField(
      { id: "rating", label: "reviews.stars" },
      () => STARS.map((n) => ({ value: n, label: t("reviews.rating", { n }) })),
      () => filter().rating?.map(String),
      (stars) => change({ rating: stars?.map(Number) }),
    ),
    choiceField(
      { id: "replied", label: "reviews.answered" },
      { yes: "reviews.answeredYes", no: "reviews.answeredNo" },
      () => filter().replied,
      (replied) => change({ replied }),
    ),
    daysField(
      { id: "written", label: "reviews.written" },
      () => [filter().written_from, filter().written_to],
      (written_from, written_to) => change({ written_from, written_to }),
    ),
  ];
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

  return (
    <>
      <PageHeader title={t("reviews.title")} description={t("reviews.description")} />
      <Collapse class="mb-2" summary={t("reviews.rules")}>
        <p class="max-w-prose pb-2 text-sm text-muted-foreground">{t("reviews.policy")}</p>
      </Collapse>
      <FilteredList
        list={list}
        views={VIEWS}
        search={t("reviews.search")}
        fields={fields}
        total={list.first()?.total}
        count={(n) => plural("reviews.count", n)}
        file="reviews.csv"
        save={() =>
          api.POST("/admin/v1/reviews/export", {
            params: { header: tenantHeader() },
            body: { locale: locale(), filter: reviewsAsked(filter()) },
            parseAs: "blob",
          })
        }
        empty={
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
        noMatch={{ title: t("reviews.noMatches") }}
      >
        <ul class="divide-y divide-border">
          <For each={list.rows()}>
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
      </FilteredList>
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
                  class="tracking-wider text-heading"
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
