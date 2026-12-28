import {
  Alert,
  Badge,
  Button,
  Card,
  Checkbox,
  Collapse,
  ConfirmDialog,
  Dialog,
  EmptyState,
  ErrorState,
  FieldGroup,
  PermissionDenied,
  SelectField,
  showToast,
  TextField,
  type Tone,
} from "@platform/ui";
import { useSearchParams } from "@solidjs/router";
import {
  createInfiniteQuery,
  createMutation,
  createQuery,
  useQueryClient,
} from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { DeliveryResult } from "../components/DeliveryResult.tsx";
import { jumpTo } from "../components/Jumps.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { RowButton, RowMenu } from "../components/Row.tsx";
import { errorMessage, formatDateTime, plural, t } from "../i18n/index.ts";
import { groupEvents } from "../lib/analytics.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { endpointLabel } from "../lib/deliveries.ts";
import { keepRowsOfSameShop, tenantKey, useMembership } from "../lib/me.ts";

type Subscription = Schemas["Subscription"];
type Delivery = Schemas["Delivery"];
type Form = { url: string; description: string; events: string[]; active: boolean };

const DELIVERY_STATUSES = ["pending", "retrying", "succeeded", "dead"] as const;
const STATUS_TONE: Record<(typeof DELIVERY_STATUSES)[number], Tone> = {
  pending: "neutral",
  retrying: "warning",
  succeeded: "success",
  dead: "error",
};
const GROUPS = ["order", "product", "inventory", "customer"] as const;
const EVENTS = [
  "order.created",
  "order.paid",
  "order.cancelled",
  "order.shipped",
  "order.refunded",
  "product.created",
  "product.updated",
  "product.deleted",
  "inventory.changed",
  "customer.created",
] as const;

const str = (v: string | string[] | undefined) => (Array.isArray(v) ? v[0] : v) ?? "";
const unavailable = (err: unknown) => err instanceof ApiError && err.status === 503;

function groupLabel(group: string): string {
  const known = GROUPS.find((g) => g === group);
  return known ? t(`webhooks.groups.${known}`) : group;
}

function eventName(event: string): string {
  const known = EVENTS.find((e) => e === event);
  return known ? t(`webhooks.names.${known}`) : event;
}

const EventNames = (props: { events: readonly string[] }) => (
  <ul class="flex flex-wrap gap-1">
    <For each={props.events}>
      {(e) => (
        <li class="rounded-sm bg-subtle px-1.5 text-xs" title={e}>
          {eventName(e)}
        </li>
      )}
    </For>
  </ul>
);

function StatusBadge(props: { status: string }) {
  const known = DELIVERY_STATUSES.find((s) => s === props.status);
  return (
    <Badge tone={known ? STATUS_TONE[known] : "neutral"}>
      {known ? t(`webhooks.statuses.${known}`) : props.status}
    </Badge>
  );
}

const ActiveBadge = (props: { active: boolean }) => (
  <Badge tone={props.active ? "success" : "neutral"}>
    {props.active ? t("webhooks.active") : t("webhooks.inactive")}
  </Badge>
);

const wide = "hidden @2xl:table-cell";

export default function Webhooks() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const [params, setParams] = useSearchParams();
  const filter = () => str(params.subscription) || undefined;
  const status = () => DELIVERY_STATUSES.find((s) => s === params.status);

  const [editing, setEditing] = createSignal<Subscription | "new" | null>(null);
  const [form, setForm] = createSignal<Form>({
    url: "",
    description: "",
    events: [],
    active: true,
  });
  const [error, setError] = createSignal<string>();
  const [removing, setRemoving] = createSignal<Subscription | null>(null);
  const [rotating, setRotating] = createSignal<Subscription | null>(null);
  const [secret, setSecret] = createSignal<string | null>(null);
  const [payload, setPayload] = createSignal<Delivery | null>(null);
  const [resending, setResending] = createSignal<Delivery | null>(null);

  const list = createQuery(() => ({
    queryKey: tenantKey("webhooks"),
    queryFn: () => unwrap(api.GET("/admin/v1/webhooks", { params: { header: tenantHeader() } })),
    enabled: can("admin"),
  }));

  const failed = createQuery(() => ({
    queryKey: tenantKey("webhook-deliveries", "any-failed"),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/webhooks/deliveries", {
          params: { header: tenantHeader(), query: { status: "dead", limit: 1 } },
        }),
      ),
    enabled: can("admin") && list.isSuccess,
  }));
  const deliveries = createInfiniteQuery(() => ({
    queryKey: tenantKey("webhook-deliveries", filter() ?? "", status() ?? ""),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/webhooks/deliveries", {
          params: {
            header: tenantHeader(),
            query: {
              subscription_id: filter(),
              status: status(),
              cursor: pageParam,
              limit: 50,
            },
          },
        }),
      ),
    placeholderData: keepRowsOfSameShop,
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
    enabled: can("admin") && list.isSuccess,
  }));
  const rows = () => deliveries.data?.pages.flatMap((p) => p.items) ?? [];
  const endpoint = (id: string) => {
    const all = list.data?.items ?? [];
    const url = all.find((s) => s.id === id)?.url;
    return (
      url &&
      endpointLabel(
        url,
        all.map((s) => s.url),
      )
    );
  };

  const refresh = () => qc.invalidateQueries({ queryKey: tenantKey("webhooks") });
  const refreshDeliveries = () =>
    qc.invalidateQueries({ queryKey: tenantKey("webhook-deliveries") });
  const toastError = (err: unknown) =>
    showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });

  const openForm = (s: Subscription | "new") => {
    setForm(
      s === "new"
        ? { url: "", description: "", events: [], active: true }
        : { url: s.url, description: s.description, events: [...s.events], active: s.active },
    );
    setError(undefined);
    setEditing(s);
  };
  const toggleEvent = (e: string, on: boolean) =>
    setForm((f) => ({
      ...f,
      events: on ? [...f.events, e] : f.events.filter((x) => x !== e),
    }));

  const save = createMutation(() => ({
    mutationFn: async (): Promise<string | null> => {
      const f = form();
      const body = {
        url: f.url.trim(),
        description: f.description.trim(),
        events: f.events,
        active: f.active,
      };
      const target = editing();
      if (target === "new") {
        const created = await unwrap(
          api.POST("/admin/v1/webhooks", { params: { header: tenantHeader() }, body }),
        );
        return created.secret;
      }
      if (target) {
        await unwrap(
          api.PATCH("/admin/v1/webhooks/{id}", {
            params: { header: tenantHeader(), path: { id: target.id } },
            body,
          }),
        );
      }
      return null;
    },
    onSuccess: async (newSecret) => {
      const created = editing() === "new";
      setEditing(null);
      await refresh();
      if (newSecret) setSecret(newSecret);
      showToast({
        title: created ? t("webhooks.created") : t("webhooks.saved"),
        closeLabel: t("common.close"),
      });
    },
    onError: (err) => setError(errorMessage(err)),
  }));

  const remove = createMutation(() => ({
    mutationFn: (id: string) =>
      unwrap(
        api.DELETE("/admin/v1/webhooks/{id}", { params: { header: tenantHeader(), path: { id } } }),
      ),
    onSuccess: async (_, id) => {
      setRemoving(null);
      if (filter() === id) setParams({ subscription: undefined });
      await Promise.all([refresh(), refreshDeliveries()]);
      showToast({ title: t("webhooks.deleted"), closeLabel: t("common.close") });
    },
    onError: (err) => {
      setRemoving(null);
      toastError(err);
    },
  }));

  const rotate = createMutation(() => ({
    mutationFn: (id: string) =>
      unwrap(
        api.POST("/admin/v1/webhooks/{id}/rotate-secret", {
          params: { header: tenantHeader(), path: { id } },
        }),
      ),
    onSuccess: async (res) => {
      setRotating(null);
      setSecret(res.secret);
      await refresh();
    },
    onError: (err) => {
      setRotating(null);
      toastError(err);
    },
  }));

  const redeliver = createMutation(() => ({
    mutationFn: (id: string) =>
      unwrap(
        api.POST("/admin/v1/webhooks/deliveries/{id}/redeliver", {
          params: { header: tenantHeader(), path: { id } },
        }),
      ),
    onSuccess: async () => {
      setResending(null);
      await refreshDeliveries();
      showToast({ title: t("webhooks.redelivered"), closeLabel: t("common.close") });
    },
    onError: (err) => {
      setResending(null);
      toastError(err);
    },
  }));

  const copySecret = async () => {
    try {
      await navigator.clipboard.writeText(secret() ?? "");
      showToast({ title: t("webhooks.copied"), closeLabel: t("common.close") });
    } catch {
      showToast({ title: t("webhooks.copyFailed"), tone: "error", closeLabel: t("common.close") });
    }
  };

  return (
    <Show
      when={can("admin")}
      fallback={
        <>
          <PageHeader title={t("webhooks.title")} />
          <PermissionDenied
            title={t("common.forbiddenTitle")}
            description={t("common.forbiddenDesc")}
          />
        </>
      }
    >
      <PageHeader
        title={t("webhooks.title")}
        description={t("webhooks.lead")}
        actions={
          <Show when={list.isSuccess}>
            <Button variant="confirm" icon="plus" onClick={() => openForm("new")}>
              {t("webhooks.new")}
            </Button>
          </Show>
        }
      />
      <Show
        when={!unavailable(list.error)}
        fallback={
          <ErrorState
            title={t("webhooks.unavailableTitle")}
            description={t("webhooks.unavailableDesc")}
          />
        }
      >
        <QueryState query={list}>
          {(data) => (
            <div class="flex flex-col gap-8">
              <Show when={failed.data?.items.length && (status() !== "dead" || filter())}>
                <Alert
                  tone="warning"
                  title={t("webhooks.someFailed")}
                  actions={
                    <Button
                      onClick={() => {
                        setParams({ status: "dead", subscription: undefined });
                        jumpTo("deliveries");
                      }}
                    >
                      {t("webhooks.showFailed")}
                    </Button>
                  }
                >
                  {t("webhooks.someFailedText")}
                </Alert>
              </Show>
              <Show
                when={data.items.length > 0}
                fallback={
                  <EmptyState
                    icon="bullhorn"
                    title={t("webhooks.emptyTitle")}
                    description={t("webhooks.emptyDesc")}
                    action={
                      <Button variant="confirm" icon="plus" onClick={() => openForm("new")}>
                        {t("webhooks.new")}
                      </Button>
                    }
                  />
                }
              >
                <Card padding="none">
                  <table class={tableClass}>
                    <thead>
                      <tr>
                        <Th>{t("webhooks.url")}</Th>
                        <Th class="hidden @3xl:table-cell">{t("webhooks.events")}</Th>
                        <Th class={wide}>{t("webhooks.status")}</Th>
                        <Th srOnly>{t("common.actions")}</Th>
                      </tr>
                    </thead>
                    <tbody>
                      <For each={data.items}>
                        {(s) => (
                          <tr class="align-top">
                            <td class={tdClass}>
                              <span class="block font-mono text-xs font-semibold break-all text-heading">
                                {s.url}
                              </span>
                              <Show when={s.description}>
                                <span class="block">{s.description}</span>
                              </Show>
                              <span class="block text-xs text-muted-foreground">
                                {t("webhooks.secretEnding", { hint: s.secret_hint })}
                              </span>
                              <div class="mt-1 flex flex-wrap items-center gap-2 text-xs text-muted-foreground @2xl:hidden">
                                <ActiveBadge active={s.active} />
                              </div>
                              <Collapse
                                class="@3xl:hidden"
                                summary={
                                  <span class="text-xs font-normal text-muted-foreground">
                                    {plural("webhooks.eventCount", s.events.length)}
                                  </span>
                                }
                              >
                                <EventNames events={s.events} />
                              </Collapse>
                            </td>
                            <td class={`${tdClass} hidden @3xl:table-cell`}>
                              <EventNames events={s.events} />
                            </td>
                            <td class={`${tdClass} ${wide}`}>
                              <ActiveBadge active={s.active} />
                            </td>
                            <td class={`${tdClass} text-right`}>
                              <RowMenu
                                name={s.url}
                                items={[
                                  {
                                    label: t("common.edit"),
                                    icon: "pencil",
                                    onSelect: () => openForm(s),
                                  },
                                  {
                                    label: t("webhooks.showDeliveries"),
                                    icon: "list-task",
                                    onSelect: () => setParams({ subscription: s.id }),
                                  },
                                  {
                                    label: t("webhooks.rotate"),
                                    icon: "retry",
                                    onSelect: () => setRotating(s),
                                  },
                                  {
                                    label: t("common.delete"),
                                    icon: "remove",
                                    danger: true,
                                    separatorBefore: true,
                                    onSelect: () => setRemoving(s),
                                  },
                                ]}
                              />
                            </td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </Card>
              </Show>

              <Show when={data.items.length > 0}>
                <Card
                  padding="none"
                  labelledBy="deliveries"
                  title={t("webhooks.deliveries")}
                  description={t("webhooks.deliveriesDesc")}
                  actions={
                    <>
                      <SelectField
                        class="w-full sm:w-72"
                        hideLabel
                        label={t("webhooks.subscription")}
                        value={filter() ?? ""}
                        options={[
                          { value: "", label: t("webhooks.allSubscriptions") },
                          ...data.items.map((s) => ({ value: s.id, label: s.url })),
                        ]}
                        onChange={(v) => setParams({ subscription: v || undefined })}
                      />
                      <SelectField
                        hideLabel
                        label={t("webhooks.status")}
                        value={status() ?? ""}
                        options={[
                          { value: "", label: t("webhooks.allStatuses") },
                          ...DELIVERY_STATUSES.map((s) => ({
                            value: s,
                            label: t(`webhooks.statuses.${s}`),
                          })),
                        ]}
                        onChange={(v) => setParams({ status: v || undefined })}
                      />
                      <Button
                        icon="retry"
                        loading={deliveries.isRefetching && !deliveries.isFetchingNextPage}
                        onClick={() => void refreshDeliveries()}
                      >
                        {t("webhooks.refresh")}
                      </Button>
                    </>
                  }
                  footer={
                    rows().length > 0 && deliveries.hasNextPage ? (
                      <Button
                        loading={deliveries.isFetchingNextPage}
                        onClick={() => void deliveries.fetchNextPage()}
                      >
                        {t("common.loadMore")}
                      </Button>
                    ) : undefined
                  }
                >
                  <QueryState query={deliveries}>
                    {() => (
                      <Show
                        when={rows().length > 0}
                        fallback={
                          <EmptyState
                            icon="list-task"
                            title={t(
                              filter() || status() ? "webhooks.noMatches" : "webhooks.noDeliveries",
                            )}
                            description={
                              filter() || status() ? undefined : t("webhooks.noDeliveriesDesc")
                            }
                          />
                        }
                      >
                        <table class={tableClass} aria-labelledby="deliveries">
                          <thead>
                            <tr>
                              <Th>{t("webhooks.event")}</Th>
                              <Th class={wide}>{t("webhooks.result")}</Th>
                              <Th srOnly>{t("common.actions")}</Th>
                            </tr>
                          </thead>
                          <tbody>
                            <For each={rows()}>
                              {(d) => (
                                <tr class="relative hover:bg-subtle">
                                  <td class={tdClass}>
                                    <RowButton onClick={() => setPayload(d)}>
                                      {eventName(d.event_type)}
                                    </RowButton>
                                    <p class="figures text-xs text-muted-foreground">
                                      {formatDateTime(d.created_at)} ·{" "}
                                      <span class="font-mono">{d.event_type}</span>
                                    </p>
                                    <Show when={!filter() && data.items.length > 1}>
                                      <p class="text-xs wrap-anywhere text-muted-foreground">
                                        {endpoint(d.subscription_id)}
                                      </p>
                                    </Show>
                                    <div class="mt-1 @2xl:hidden">
                                      <DeliveryResult
                                        of={d}
                                        badge={<StatusBadge status={d.status} />}
                                      />
                                    </div>
                                  </td>
                                  <td class={`${tdClass} ${wide}`}>
                                    <DeliveryResult
                                      of={d}
                                      badge={<StatusBadge status={d.status} />}
                                    />
                                  </td>
                                  <td class={`${tdClass} text-right`}>
                                    <Show when={d.status === "succeeded"}>
                                      <RowMenu
                                        name={`${eventName(d.event_type)}, ${formatDateTime(d.created_at)}`}
                                        items={[
                                          {
                                            label: t("webhooks.redeliver"),
                                            icon: "retry",
                                            onSelect: () => setResending(d),
                                          },
                                        ]}
                                      />
                                    </Show>
                                    <Show when={d.status === "dead"}>
                                      <Button
                                        category="tertiary"
                                        size="small"
                                        class="relative z-10 whitespace-nowrap"
                                        loading={
                                          redeliver.isPending && redeliver.variables === d.id
                                        }
                                        onClick={() => redeliver.mutate(d.id)}
                                      >
                                        {t("webhooks.redeliver")}
                                        <span class="sr-only">
                                          : {eventName(d.event_type)},{" "}
                                          {formatDateTime(d.created_at)}
                                        </span>
                                      </Button>
                                    </Show>
                                  </td>
                                </tr>
                              )}
                            </For>
                          </tbody>
                        </table>
                      </Show>
                    )}
                  </QueryState>
                </Card>
              </Show>

              <Dialog
                open={editing() !== null}
                onOpenChange={(o) => !o && setEditing(null)}
                title={editing() === "new" ? t("webhooks.new") : t("webhooks.edit")}
              >
                <form
                  class="flex flex-col gap-4"
                  onSubmit={(e) => {
                    e.preventDefault();
                    save.mutate();
                  }}
                >
                  <TextField
                    label={t("webhooks.url")}
                    type="url"
                    value={form().url}
                    onChange={(url) => setForm((f) => ({ ...f, url }))}
                    description={t("webhooks.urlHint")}
                    placeholder="https://"
                    required
                    maxLength={2048}
                  />
                  <TextField
                    label={t("webhooks.description")}
                    value={form().description}
                    onChange={(description) => setForm((f) => ({ ...f, description }))}
                    maxLength={200}
                  />
                  <FieldGroup legend={t("webhooks.events")} description={t("webhooks.eventsHint")}>
                    <div class="grid gap-4 sm:grid-cols-2">
                      <For each={groupEvents(data.event_types)}>
                        {(g) => (
                          <fieldset class="flex flex-col gap-1.5">
                            <legend class="mb-1 text-sm font-semibold text-heading">
                              {groupLabel(g.group)}
                            </legend>
                            <For each={g.events}>
                              {(e) => (
                                <Checkbox
                                  label={eventName(e)}
                                  description={e}
                                  checked={form().events.includes(e)}
                                  onChange={(on) => toggleEvent(e, on)}
                                />
                              )}
                            </For>
                          </fieldset>
                        )}
                      </For>
                    </div>
                  </FieldGroup>
                  <Checkbox
                    label={t("webhooks.active")}
                    description={t("webhooks.activeHint")}
                    checked={form().active}
                    onChange={(active) => setForm((f) => ({ ...f, active }))}
                  />
                  <Show when={error()}>
                    <Alert tone="error">{error()}</Alert>
                  </Show>
                  <div class="flex justify-end gap-2">
                    <Button onClick={() => setEditing(null)}>{t("common.cancel")}</Button>
                    <Button
                      type="submit"
                      variant="confirm"
                      loading={save.isPending}
                      disabled={form().url.trim() === "" || form().events.length === 0}
                    >
                      {editing() === "new" ? t("common.create") : t("common.save")}
                    </Button>
                  </div>
                </form>
              </Dialog>
            </div>
          )}
        </QueryState>
      </Show>

      <Dialog
        open={secret() !== null}
        onOpenChange={(o) => !o && setSecret(null)}
        title={t("webhooks.secretTitle")}
        description={t("webhooks.secretOnce")}
      >
        <div class="flex flex-col gap-4">
          <div class="flex items-end gap-2">
            <TextField
              class="min-w-0 flex-1"
              inputClass="font-mono"
              label={t("webhooks.secret")}
              value={secret() ?? ""}
              onChange={() => undefined}
              readOnly
            />
            <Button onClick={() => void copySecret()}>{t("webhooks.copy")}</Button>
          </div>
          <Alert tone="info" title={t("webhooks.verifyTitle")}>
            {t("webhooks.verifyText")}
          </Alert>
          <div class="flex justify-end">
            <Button variant="confirm" onClick={() => setSecret(null)}>
              {t("webhooks.secretStored")}
            </Button>
          </div>
        </div>
      </Dialog>

      <Dialog
        open={payload() !== null}
        onOpenChange={(o) => !o && setPayload(null)}
        title={t("webhooks.payloadTitle", { event: eventName(payload()?.event_type ?? "") })}
        footer={<Button onClick={() => setPayload(null)}>{t("common.close")}</Button>}
      >
        <pre class="max-h-96 overflow-auto rounded-md border border-border bg-subtle p-3 font-mono text-xs">
          {JSON.stringify(payload()?.payload, null, 2)}
        </pre>
      </Dialog>

      <ConfirmDialog
        open={resending() !== null}
        onOpenChange={(o) => !o && setResending(null)}
        title={t("webhooks.redeliverTitle", { event: eventName(resending()?.event_type ?? "") })}
        description={t("webhooks.redeliverDesc")}
        confirmLabel={t("webhooks.redeliver")}
        cancelLabel={t("common.cancel")}
        pending={redeliver.isPending}
        onConfirm={() => {
          const d = resending();
          if (d) redeliver.mutate(d.id);
        }}
      />

      <ConfirmDialog
        open={rotating() !== null}
        onOpenChange={(o) => !o && setRotating(null)}
        title={t("webhooks.rotateTitle")}
        description={t("webhooks.rotateDesc")}
        confirmLabel={t("webhooks.rotate")}
        cancelLabel={t("common.cancel")}
        pending={rotate.isPending}
        onConfirm={() => {
          const s = rotating();
          if (s) rotate.mutate(s.id);
        }}
      />

      <ConfirmDialog
        open={removing() !== null}
        onOpenChange={(o) => !o && setRemoving(null)}
        title={t("webhooks.deleteTitle", { url: removing()?.url ?? "" })}
        description={t("webhooks.deleteDesc")}
        confirmLabel={t("common.delete")}
        cancelLabel={t("common.cancel")}
        danger
        pending={remove.isPending}
        onConfirm={() => {
          const s = removing();
          if (s) remove.mutate(s.id);
        }}
      />
    </Show>
  );
}
