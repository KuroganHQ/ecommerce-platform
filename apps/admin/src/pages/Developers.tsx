import {
  Alert,
  Badge,
  Button,
  Card,
  ConfirmDialog,
  Dialog,
  EmptyState,
  FieldGroup,
  linkClass,
  PermissionDenied,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { errorMessage, formatDate, formatDateTime, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import {
  type Access,
  accessOf,
  firstRequest,
  SCOPE_AREAS,
  type ScopeArea,
  scopesOf,
} from "../lib/api-keys.ts";
import { API_ORIGIN, DEVELOPER_DOCS_URL } from "../lib/config.ts";
import { tenantKey, useMembership } from "../lib/me.ts";

type ApiKey = Schemas["ApiKey"];

async function copy(text: string) {
  const copied = await navigator.clipboard.writeText(text).then(
    () => true,
    () => false,
  );
  showToast({
    title: t(copied ? "developers.copied" : "developers.copyFailed"),
    tone: copied ? undefined : "error",
    closeLabel: t("common.close"),
  });
}

function Allowed(props: { scopes: readonly string[] }) {
  const access = () => accessOf(props.scopes);
  return (
    <ul class="flex flex-wrap gap-1">
      <For each={SCOPE_AREAS.filter(({ area }) => access()[area])}>
        {({ area }) => (
          <li class="rounded-sm bg-subtle px-1.5 text-xs">
            {t(`developers.areas.${area}.name`)}:{" "}
            {t(`developers.allowed.${access()[area] ?? "read"}`)}
          </li>
        )}
      </For>
    </ul>
  );
}

function NewKey(props: { onClose: () => void; onCreated: (key: string) => void }) {
  const [name, setName] = createSignal("");
  const [access, setAccess] = createSignal<Access>({});
  const create = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/api-keys", {
          params: { header: tenantHeader() },
          body: { name: name().trim(), scopes: scopesOf(access()) },
        }),
      ),
    onSuccess: (created) => props.onCreated(created.key),
  }));
  const choose = (area: ScopeArea, level: string) =>
    setAccess(({ [area]: _, ...others }) =>
      level === "read" || level === "write" ? { ...others, [area]: level } : others,
    );

  return (
    <form
      class="flex flex-col gap-5"
      onSubmit={(e) => {
        e.preventDefault();
        create.mutate();
      }}
    >
      <TextField
        label={t("developers.name")}
        description={t("developers.nameHint")}
        value={name()}
        onChange={setName}
        maxLength={80}
        required
      />
      <FieldGroup legend={t("developers.access")} description={t("developers.accessHint")}>
        <ul class="divide-y divide-border">
          <For each={SCOPE_AREAS}>
            {({ area, levels, personal }) => (
              <li class="flex flex-col gap-2 py-3 first:pt-0 last:pb-0 sm:flex-row sm:items-center sm:justify-between sm:gap-6">
                <div class="min-w-0">
                  <p class="flex flex-wrap items-center gap-2 text-sm font-semibold text-heading">
                    {t(`developers.areas.${area}.name`)}
                    <Show when={personal}>
                      <Badge tone="warning">{t("developers.personal")}</Badge>
                    </Show>
                  </p>
                  <p class="text-xs text-muted-foreground">{t(`developers.areas.${area}.desc`)}</p>
                </div>
                <SelectField
                  class="shrink-0 sm:w-52"
                  hideLabel
                  label={t(`developers.areas.${area}.name`)}
                  value={access()[area] ?? "none"}
                  options={(["none", ...levels] as const).map((level) => ({
                    value: level,
                    label: t(`developers.levels.${level}`),
                  }))}
                  onChange={(level) => choose(area, level)}
                />
              </li>
            )}
          </For>
        </ul>
      </FieldGroup>
      <Show when={create.error}>
        <Alert tone="error">{errorMessage(create.error)}</Alert>
      </Show>
      <div class="flex justify-end gap-2">
        <Button onClick={props.onClose}>{t("common.cancel")}</Button>
        <Button
          type="submit"
          variant="confirm"
          loading={create.isPending}
          disabled={name().trim() === "" || scopesOf(access()).length === 0}
        >
          {t("developers.create")}
        </Button>
      </div>
    </form>
  );
}

function Keys(props: { items: ApiKey[]; onNew: () => void; onRevoke: (key: ApiKey) => void }) {
  return (
    <Card padding="none" labelledBy="keys" title={t("developers.keys")}>
      <Show
        when={props.items.length > 0}
        fallback={
          <EmptyState
            icon="connected"
            title={t("developers.emptyTitle")}
            description={t("developers.emptyDesc")}
            action={
              <Button variant="confirm" icon="plus" onClick={props.onNew}>
                {t("developers.new")}
              </Button>
            }
          />
        }
      >
        <ul class="divide-y divide-border" aria-labelledby="keys">
          <For each={props.items}>
            {(key) => (
              <li class="flex items-start justify-between gap-4 px-4 py-4 sm:px-5">
                <div class="flex min-w-0 flex-col gap-1.5">
                  <p class="font-semibold wrap-anywhere text-heading">{key.name}</p>
                  <Allowed scopes={key.scopes} />
                  <p class="text-xs text-muted-foreground">
                    <span class="font-mono">ecp_…{key.hint}</span> ·{" "}
                    {t("developers.createdOn", { date: formatDate(key.created_at) })} ·{" "}
                    {key.last_used_at
                      ? t("developers.usedAt", { at: formatDateTime(key.last_used_at) })
                      : t("developers.neverUsed")}
                  </p>
                </div>
                <Button
                  size="small"
                  class="shrink-0"
                  aria-label={`${t("developers.revoke")}: ${key.name}`}
                  onClick={() => props.onRevoke(key)}
                >
                  {t("developers.revoke")}
                </Button>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </Card>
  );
}

const FirstRequest = () => (
  <Card labelledBy="first-request" title={t("developers.first")}>
    <div class="flex flex-col gap-4">
      <p class="max-w-prose text-sm">{t("developers.firstText")}</p>
      <div class="flex items-end gap-2">
        <TextField
          class="min-w-0 flex-1"
          inputClass="font-mono"
          label={t("developers.address")}
          value={`${API_ORIGIN}/admin/v1`}
          onChange={() => undefined}
          readOnly
        />
        <Button
          aria-label={`${t("developers.copy")}: ${t("developers.address")}`}
          onClick={() => void copy(`${API_ORIGIN}/admin/v1`)}
        >
          {t("developers.copy")}
        </Button>
      </div>
      <pre class="rounded-md border border-border bg-subtle p-3 font-mono text-xs wrap-anywhere whitespace-pre-wrap">
        {firstRequest(API_ORIGIN)}
      </pre>
      <Button class="self-start" onClick={() => void copy(firstRequest(API_ORIGIN))}>
        {t("developers.copyExample")}
      </Button>
    </div>
  </Card>
);

const More = () => (
  <Card labelledBy="more" title={t("developers.more")}>
    <ul class="flex flex-col gap-4 text-sm">
      <li>
        <A href="/settings/webhooks" class={linkClass}>
          {t("nav.webhooks")}
        </A>
        <p class="text-muted-foreground">{t("developers.webhooksDesc")}</p>
      </li>
      <Show when={DEVELOPER_DOCS_URL}>
        <li>
          <a href={DEVELOPER_DOCS_URL} target="_blank" rel="noopener" class={linkClass}>
            {t("developers.docs")}
          </a>
          <p class="text-muted-foreground">{t("developers.docsDesc")}</p>
        </li>
      </Show>
    </ul>
  </Card>
);

export default function Developers() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const [adding, setAdding] = createSignal(false);
  const [created, setCreated] = createSignal<string>();
  const [revoking, setRevoking] = createSignal<ApiKey>();
  const keys = createQuery(() => ({
    queryKey: tenantKey("api-keys"),
    queryFn: () => unwrap(api.GET("/admin/v1/api-keys", { params: { header: tenantHeader() } })),
    enabled: can("admin"),
  }));
  const refresh = () => qc.invalidateQueries({ queryKey: tenantKey("api-keys") });
  const revoke = createMutation(() => ({
    mutationFn: (id: string) =>
      unwrap(
        api.DELETE("/admin/v1/api-keys/{id}", { params: { header: tenantHeader(), path: { id } } }),
      ),
    onSuccess: async () => {
      setRevoking(undefined);
      await refresh();
      showToast({ title: t("developers.revoked"), closeLabel: t("common.close") });
    },
    onError: (err) => {
      setRevoking(undefined);
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
    },
  }));

  return (
    <Show
      when={can("admin")}
      fallback={
        <>
          <PageHeader title={t("developers.title")} />
          <PermissionDenied
            title={t("common.forbiddenTitle")}
            description={t("common.forbiddenDesc")}
          />
        </>
      }
    >
      <PageHeader
        title={t("developers.title")}
        description={t("developers.lead")}
        actions={
          <Show when={keys.data?.items.length}>
            <Button variant="confirm" icon="plus" onClick={() => setAdding(true)}>
              {t("developers.new")}
            </Button>
          </Show>
        }
      />
      <div class="flex max-w-3xl flex-col gap-6">
        <QueryState query={keys}>
          {(data) => (
            <Keys items={data.items} onNew={() => setAdding(true)} onRevoke={setRevoking} />
          )}
        </QueryState>
        <FirstRequest />
        <More />
      </div>

      <Dialog open={adding()} onOpenChange={setAdding} title={t("developers.new")}>
        <NewKey
          onClose={() => setAdding(false)}
          onCreated={(key) => {
            setAdding(false);
            setCreated(key);
            void refresh();
          }}
        />
      </Dialog>

      <Dialog
        open={created() !== undefined}
        onOpenChange={(open) => !open && setCreated(undefined)}
        title={t("developers.createdTitle")}
        description={t("developers.createdDesc")}
      >
        <div class="flex flex-col gap-4">
          <div class="flex items-end gap-2">
            <TextField
              class="min-w-0 flex-1"
              inputClass="font-mono"
              label={t("developers.key")}
              value={created() ?? ""}
              onChange={() => undefined}
              readOnly
            />
            <Button onClick={() => void copy(created() ?? "")}>{t("developers.copy")}</Button>
          </div>
          <Alert tone="warning">{t("developers.keepSecret")}</Alert>
          <div class="flex justify-end">
            <Button variant="confirm" onClick={() => setCreated(undefined)}>
              {t("developers.stored")}
            </Button>
          </div>
        </div>
      </Dialog>

      <ConfirmDialog
        open={revoking() !== undefined}
        onOpenChange={(open) => !open && setRevoking(undefined)}
        title={t("developers.revokeTitle", { name: revoking()?.name ?? "" })}
        description={t("developers.revokeDesc")}
        confirmLabel={t("developers.revoke")}
        cancelLabel={t("common.cancel")}
        danger
        pending={revoke.isPending}
        onConfirm={() => {
          const key = revoking();
          if (key) revoke.mutate(key.id);
        }}
      />
    </Show>
  );
}
