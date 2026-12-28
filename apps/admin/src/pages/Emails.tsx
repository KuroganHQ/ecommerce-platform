import {
  Alert,
  Badge,
  Button,
  Card,
  Collapse,
  ConfirmDialog,
  Dialog,
  EmptyState,
  type FilterField,
  PermissionDenied,
  SearchBox,
  showToast,
  Tabs,
  TextField,
  type Tone,
} from "@platform/ui";
import {
  createInfiniteQuery,
  createMutation,
  createQuery,
  useQueryClient,
} from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { createFilteredList, FilteredList } from "../components/FilteredList.tsx";
import { daysField, optionsField, pickField } from "../components/filter-fields.tsx";
import { customerName } from "../components/order/shared.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { RowButton } from "../components/Row.tsx";
import {
  errorMessage,
  formatDate,
  formatDateTime,
  languageInText,
  locale,
  plural,
  t,
} from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { emailName, mailProblem, TEMPLATES } from "../lib/emails.ts";
import { EMAIL_STATUSES, EMAIL_STREAMS, emailFilter, emailsAsked } from "../lib/log-filter.ts";
import { keepRowsOfSameShop, tenantKey, useMembership } from "../lib/me.ts";
import { isErased } from "../lib/orders.ts";

type Message = Schemas["MessageSummary"];
type Suppression = Schemas["Suppression"];

const statusTone: Record<string, Tone> = {
  pending: "info",
  sending: "info",
  accepted: "success",
  uncertain: "warning",
  failed: "error",
};
const known = <T extends string>(list: readonly T[], v: string): T | undefined =>
  list.find((x) => x === v);

function statusLabel(s: string): string {
  const k = known(EMAIL_STATUSES, s);
  return k ? t(`emails.status_${k}`) : s;
}

function streamLabel(s: string): string {
  const k = known(EMAIL_STREAMS, s);
  return k ? t(`emails.stream_${k}`) : s;
}

const title = (m: Message | null) =>
  m === null ? "" : isErased(m.to_email) ? emailName(m.template) : m.subject;

const reason = (s: Suppression) => {
  const why = known(["bounce", "complaint", "ecomail_bounce", "manual"], s.reason);
  return why ? t(`emails.reason_${why}`) : s.reason;
};

const StatusBadge = (props: { status: string }) => (
  <Badge tone={statusTone[props.status] ?? "neutral"}>{statusLabel(props.status)}</Badge>
);

const Problem = (props: { of: Message }) => (
  <Show when={props.of.status !== "accepted" && props.of.last_error}>
    {(error) => (
      <p class="mt-1 line-clamp-2 text-xs wrap-anywhere text-muted-foreground">
        {mailProblem(error())}
      </p>
    )}
  </Show>
);

const Times = (props: { of: Message }) => {
  const created = () => formatDateTime(props.of.created_at);
  const end = () => {
    const at = props.of.accepted_at ?? props.of.failed_at;
    return at && formatDateTime(at);
  };
  const outcome = () => (props.of.accepted_at ? "sent" : "failed");
  const waits = () => props.of.status === "pending" || props.of.status === "sending";
  return (
    <Show
      when={end() !== created()}
      fallback={<span>{t(`emails.${outcome()}At`, { at: created() })}</span>}
    >
      <span class="block">
        {t(waits() ? "emails.waitingSince" : "emails.createdAt", { at: created() })}
      </span>
      <Show when={end()}>
        {(at) => <span class="block">{t(`emails.${outcome()}Later`, { at: at() })}</span>}
      </Show>
    </Show>
  );
};

const wide = "hidden @2xl:table-cell";

export function MessageDetail(props: { id: string }) {
  const detail = createQuery(() => ({
    queryKey: tenantKey("email", props.id),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/emails/{id}", {
          params: { header: tenantHeader(), path: { id: props.id } },
        }),
      ),
  }));
  return (
    <QueryState query={detail}>
      {(m) => (
        <div class="flex flex-col gap-3">
          <dl class="grid gap-x-4 gap-y-2 text-sm sm:grid-cols-[max-content_1fr] [&_dt]:text-muted-foreground">
            <dt class="text-muted-foreground">{t("emails.to")}</dt>
            <dd class="wrap-anywhere">{customerName(null, m.to_email)}</dd>
            <dt class="text-muted-foreground">{t("emails.subject")}</dt>
            <dd>{title(m)}</dd>
            <dt class="text-muted-foreground">{t("emails.template")}</dt>
            <dd>
              {emailName(m.template)} · {languageInText(m.locale)}
            </dd>
            <dt class="text-muted-foreground">{t("emails.status")}</dt>
            <dd>
              {statusLabel(m.status)}
              <Show when={m.status === "uncertain"}>. {t("emails.uncertainWhy")}</Show>
              <Show when={m.attempts > 1}> ({plural("deliveries.attempts", m.attempts)})</Show>
            </dd>
            <dt class="text-muted-foreground">{t("emails.created")}</dt>
            <dd class="figures">{formatDateTime(m.created_at)}</dd>
            <Show when={m.accepted_at}>
              {(a) => (
                <>
                  <dt class="text-muted-foreground">{t("emails.accepted")}</dt>
                  <dd class="figures">{formatDateTime(a())}</dd>
                </>
              )}
            </Show>
            <Show when={m.failed_at}>
              {(at) => (
                <>
                  <dt class="text-muted-foreground">{t("emails.status_failed")}</dt>
                  <dd class="figures">{formatDateTime(at())}</dd>
                </>
              )}
            </Show>
            <Show when={m.last_error}>
              {(e) => (
                <>
                  <dt class="text-muted-foreground">{t("emails.lastError")}</dt>
                  <dd class="text-error-700">{mailProblem(e())}</dd>
                </>
              )}
            </Show>
          </dl>
          <Show
            when={m.html}
            fallback={
              <p role="note" class="rounded-md border border-border bg-subtle p-3 text-sm">
                {m.sensitive ? t("emails.sensitive") : t("emails.noBody")}
              </p>
            }
          >
            {(html) => (
              <iframe
                title={t("emails.body")}
                sandbox=""
                srcdoc={html()}
                class="h-96 w-full rounded-md border border-border bg-white"
              />
            )}
          </Show>
          <Collapse summary={t("audit.technical")}>
            <dl class="grid gap-x-4 gap-y-2 text-sm sm:grid-cols-[max-content_1fr] [&_dt]:text-muted-foreground">
              <dt>{t("emails.sendingStream")}</dt>
              <dd>{streamLabel(m.stream)}</dd>
              <Show when={m.last_error}>
                {(answer) => (
                  <>
                    <dt>{t("emails.serverAnswer")}</dt>
                    <dd class="font-mono text-xs wrap-anywhere">{answer()}</dd>
                  </>
                )}
              </Show>
              <Show when={m.list_unsubscribe}>
                {(header) => (
                  <>
                    <dt>{t("emails.unsubscribeHeader")}</dt>
                    <dd class="font-mono text-xs break-all">{header()}</dd>
                  </>
                )}
              </Show>
            </dl>
          </Collapse>
          <Show when={m.text}>
            {(text) => (
              <Collapse summary={t("marketing.plainText")}>
                <pre class="max-h-64 overflow-auto rounded-md border border-border bg-subtle p-3 font-mono text-xs whitespace-pre-wrap">
                  {text()}
                </pre>
              </Collapse>
            )}
          </Show>
        </div>
      )}
    </QueryState>
  );
}

function MessageLog() {
  const [open, setOpen] = createSignal<Message | null>(null);
  const list = createFilteredList({
    name: "emails",
    read: emailFilter,
    load: (filter, cursor) =>
      unwrap(
        api.GET("/admin/v1/emails", {
          params: { header: tenantHeader(), query: { ...emailsAsked(filter), limit: 50, cursor } },
        }),
      ),
  });
  const { filter, change } = list;
  const fields: readonly FilterField[] = [
    optionsField(
      { id: "status", label: "emails.status" },
      () => EMAIL_STATUSES.map((value) => ({ value, label: t(`emails.status_${value}`) })),
      () => filter().status,
      (status) => change({ status }),
    ),
    optionsField(
      { id: "template", label: "emails.kind" },
      () => TEMPLATES.map((value) => ({ value, label: emailName(value) })),
      () => filter().template,
      (template) => change({ template }),
    ),
    daysField(
      { id: "created", label: "emails.createdFilter" },
      () => [filter().created_from, filter().created_to],
      (created_from, created_to) => change({ created_from, created_to }),
    ),
    pickField(
      { id: "stream", label: "emails.purpose" },
      () => EMAIL_STREAMS.map((value) => ({ value, label: t(`emails.stream_${value}`) })),
      () => filter().stream,
      (stream) => change({ stream }),
    ),
  ];
  return (
    <div class="pt-4">
      <FilteredList
        list={list}
        search={t("emails.searchTo")}
        fields={fields}
        total={list.first()?.total}
        count={(n) => plural("emails.count", n)}
        file="sent-emails.csv"
        save={() =>
          api.POST("/admin/v1/emails/export", {
            params: { header: tenantHeader() },
            body: { locale: locale(), filter: emailsAsked(filter()) },
            parseAs: "blob",
          })
        }
        empty={
          <EmptyState icon="mail" title={t("emails.empty")} description={t("emails.emptyDesc")} />
        }
        noMatch={{ title: t("emails.noMatches") }}
      >
        <table class={tableClass} aria-label={t("emails.log")}>
          <thead>
            <tr>
              <Th>{t("emails.email")}</Th>
              <Th class="hidden @3xl:table-cell">{t("emails.template")}</Th>
              <Th class={wide}>{t("emails.status")}</Th>
              <Th class={wide}>{t("emails.when")}</Th>
            </tr>
          </thead>
          <tbody>
            <For each={list.rows()}>
              {(m) => (
                <tr class="relative hover:bg-subtle">
                  <td class={tdClass}>
                    <RowButton onClick={() => setOpen(m)}>{title(m)}</RowButton>
                    <p class="text-xs wrap-anywhere text-muted-foreground">
                      {isErased(m.to_email)
                        ? t("orders.removedCustomer")
                        : t("emails.toPerson", { email: m.to_email })}
                    </p>
                    <p class="text-xs text-muted-foreground @3xl:hidden">{emailName(m.template)}</p>
                    <div class="figures mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground @2xl:hidden">
                      <StatusBadge status={m.status} />
                      <span>
                        <Times of={m} />
                      </span>
                    </div>
                    <div class="@2xl:hidden">
                      <Problem of={m} />
                    </div>
                  </td>
                  <td class={`${tdClass} hidden text-muted-foreground @3xl:table-cell`}>
                    {emailName(m.template)}
                  </td>
                  <td class={`${tdClass} ${wide}`}>
                    <StatusBadge status={m.status} />
                    <Problem of={m} />
                  </td>
                  <td class={`${tdClass} figures whitespace-nowrap text-muted-foreground ${wide}`}>
                    <Times of={m} />
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </FilteredList>
      <Dialog
        open={open() !== null}
        onOpenChange={(o) => !o && setOpen(null)}
        title={title(open())}
        closeLabel={t("common.close")}
        size="md"
      >
        <Show when={open()}>{(m) => <MessageDetail id={m().id} />}</Show>
      </Dialog>
    </div>
  );
}

function Suppressions() {
  const qc = useQueryClient();
  const [q, setQ] = createSignal("");
  const [adding, setAdding] = createSignal(false);
  const [email, setEmail] = createSignal("");
  const [note, setNote] = createSignal("");
  const [error, setError] = createSignal<string>();
  const [removing, setRemoving] = createSignal<Suppression | null>(null);
  const list = createInfiniteQuery(() => ({
    queryKey: tenantKey("email-suppressions", q().trim()),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/email-suppressions", {
          params: {
            header: tenantHeader(),
            query: { q: q().trim() || undefined, after: pageParam, limit: 50 },
          },
        }),
      ),
    placeholderData: keepRowsOfSameShop,
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_after ?? undefined,
  }));
  const rows = () => list.data?.pages.flatMap((p) => p.items) ?? [];
  const refresh = () => qc.invalidateQueries({ queryKey: tenantKey("email-suppressions") });

  const add = createMutation(() => ({
    mutationFn: (body: Schemas["SuppressionInput"]) =>
      unwrap(
        api.POST("/admin/v1/email-suppressions", { params: { header: tenantHeader() }, body }),
      ),
    onSuccess: async () => {
      setAdding(false);
      await refresh();
      showToast({ title: t("emails.suppressed"), closeLabel: t("common.close") });
    },
    onError: (err) => setError(errorMessage(err)),
  }));
  const remove = createMutation(() => ({
    mutationFn: (address: string) =>
      unwrap(
        api.DELETE("/admin/v1/email-suppressions", {
          params: { header: tenantHeader(), query: { email: address } },
        }),
      ),
    onSuccess: async () => {
      setRemoving(null);
      await refresh();
      showToast({ title: t("emails.unsuppressed"), closeLabel: t("common.close") });
    },
    onError: (err) => {
      setRemoving(null);
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
    },
  }));

  return (
    <div class="flex flex-col gap-4 pt-4">
      <p class="text-sm text-muted-foreground">{t("emails.suppressionsDesc")}</p>
      <div class="flex flex-wrap items-center gap-2">
        <SearchBox
          class="min-w-60 flex-1"
          label={t("emails.searchSuppressions")}
          placeholder={t("emails.searchSuppressions")}
          clearLabel={t("common.clearSearch")}
          value={q()}
          onChange={setQ}
        />
        <Button
          icon="plus"
          variant="confirm"
          onClick={() => {
            setEmail("");
            setNote("");
            setError(undefined);
            setAdding(true);
          }}
        >
          {t("emails.addSuppression")}
        </Button>
      </div>
      <QueryState query={list}>
        {() => (
          <Show
            when={rows().length > 0}
            fallback={
              <EmptyState
                icon="lock"
                title={t("emails.noSuppressions")}
                description={t("emails.noSuppressionsDesc")}
              />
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
              <table class={tableClass} aria-label={t("emails.suppressions")}>
                <thead>
                  <tr>
                    <Th>{t("emails.address")}</Th>
                    <Th class={wide}>{t("emails.reason")}</Th>
                    <Th class={wide}>{t("emails.blockedSince")}</Th>
                    <Th srOnly>{t("common.actions")}</Th>
                  </tr>
                </thead>
                <tbody>
                  <For each={rows()}>
                    {(s) => (
                      <tr>
                        <td class={tdClass}>
                          <p class="font-semibold wrap-anywhere text-heading">{s.email}</p>
                          <p class="text-xs text-muted-foreground @2xl:hidden">
                            {reason(s)} · {formatDate(s.created_at)}
                          </p>
                          <Show when={s.note}>
                            <p class="text-xs wrap-anywhere text-muted-foreground">{s.note}</p>
                          </Show>
                        </td>
                        <td class={`${tdClass} ${wide}`}>{reason(s)}</td>
                        <td
                          class={`${tdClass} figures whitespace-nowrap text-muted-foreground ${wide}`}
                        >
                          {formatDate(s.created_at)}
                        </td>
                        <td class={`${tdClass} text-right`}>
                          <Button category="tertiary" size="small" onClick={() => setRemoving(s)}>
                            {t("emails.unblock")}
                            <span class="sr-only">: {s.email}</span>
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

      <Dialog
        open={adding()}
        onOpenChange={setAdding}
        title={t("emails.addSuppression")}
        description={t("emails.addSuppressionDesc")}
      >
        <form
          class="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            setError(undefined);
            add.mutate({ email: email().trim(), note: note().trim() || null });
          }}
        >
          <TextField
            type="email"
            label={t("emails.address")}
            value={email()}
            onChange={setEmail}
            required
            maxLength={254}
          />
          <TextField label={t("emails.note")} value={note()} onChange={setNote} maxLength={500} />
          <Show when={error()}>
            <Alert tone="error">{error()}</Alert>
          </Show>
          <div class="flex justify-end gap-2">
            <Button onClick={() => setAdding(false)}>{t("common.cancel")}</Button>
            <Button type="submit" variant="confirm" loading={add.isPending}>
              {t("emails.block")}
            </Button>
          </div>
        </form>
      </Dialog>

      <ConfirmDialog
        open={removing() !== null}
        onOpenChange={(o) => !o && setRemoving(null)}
        title={t("emails.removeTitle", { email: removing()?.email ?? "" })}
        description={t("emails.removeDesc")}
        confirmLabel={t("emails.unblock")}
        cancelLabel={t("common.cancel")}
        danger
        pending={remove.isPending}
        onConfirm={() => {
          const s = removing();
          if (s) remove.mutate(s.email);
        }}
      />
    </div>
  );
}

/** Emails (WP18, owners/admins): what the shop sent, and addresses it never mails. */
export default function Emails() {
  const { can } = useMembership();
  const [tab, setTab] = createSignal("log");
  return (
    <>
      <PageHeader title={t("emails.log")} description={t("emails.description")} />
      <Show
        when={can("admin")}
        fallback={
          <PermissionDenied
            title={t("common.forbiddenTitle")}
            description={t("common.forbiddenDesc")}
          />
        }
      >
        <Tabs
          label={t("emails.log")}
          value={tab()}
          onChange={setTab}
          items={[
            { value: "log", label: t("emails.allMessages"), content: () => <MessageLog /> },
            {
              value: "suppressions",
              label: t("emails.suppressions"),
              content: () => <Suppressions />,
            },
          ]}
        />
      </Show>
    </>
  );
}
