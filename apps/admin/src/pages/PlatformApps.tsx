import {
  Alert,
  Badge,
  Button,
  Card,
  Dialog,
  EmptyState,
  linkClass,
  PermissionDenied,
  SegmentedControl,
  showToast,
  TextField,
} from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { AppAccess } from "../components/AppAccess.tsx";
import { AppIcon } from "../components/AppIcon.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { errorMessage, formatDateTime, t } from "../i18n/index.ts";
import { api, type Schemas, unwrap } from "../lib/api.ts";
import type { AppRevision } from "../lib/apps.ts";
import { mediaUrl } from "../lib/config.ts";
import { useMe } from "../lib/me.ts";
import { claims } from "../lib/session.ts";

type PlatformApp = Schemas["PlatformApp"];
type Deed = "list" | "return" | "suspend" | "allow";
const VIEWS = ["waiting", "listed", "suspended"] as const;
type View = (typeof VIEWS)[number];

const belongs: Record<View, (app: PlatformApp) => boolean> = {
  waiting: (app) => app.waiting !== null && app.waiting !== undefined,
  listed: (app) => Boolean(app.listed) && !app.suspended,
  suspended: (app) => Boolean(app.suspended),
};

const Address = (props: { name: string; url: string }) => (
  <div>
    <dt class="text-xs text-muted-foreground">{props.name}</dt>
    <dd class="font-mono text-xs wrap-anywhere">{props.url}</dd>
  </div>
);

function AppCard(props: { app: PlatformApp; view: View; onDeed: (deed: Deed) => void }) {
  const shown = (): AppRevision | null | undefined =>
    props.view === "waiting" ? props.app.waiting : (props.app.listed ?? props.app.waiting);
  return (
    <Show when={shown()}>
      {(revision) => (
        <Card
          labelledBy={`app-${props.app.id}`}
          title={revision().name}
          description={[
            t("platformApps.from", { shop: props.app.home_shop }),
            ...(props.view === "waiting" && props.app.submitted_at
              ? [formatDateTime(props.app.submitted_at)]
              : []),
          ].join(" · ")}
          actions={
            <Show when={props.app.listed && props.view === "waiting"}>
              <Badge tone="info">{t("platformApps.newVersion")}</Badge>
            </Show>
          }
        >
          <div class="flex flex-col gap-5">
            <Show when={props.app.suspended}>
              {(reason) => <Alert tone="error">{reason()}</Alert>}
            </Show>
            <div class="flex gap-4">
              <AppIcon
                large
                category={revision().category}
                picture={revision().icon_key ? mediaUrl(revision().icon_key ?? "") : undefined}
              />
              <div class="min-w-0 text-sm wrap-anywhere">
                <p class="font-semibold text-heading">{revision().tagline}</p>
                <p class="whitespace-pre-line">{revision().description}</p>
              </div>
            </div>
            <AppAccess
              asks={revision()}
              agreed={props.view === "waiting" ? (props.app.listed ?? undefined) : undefined}
            />
            <dl class="grid gap-3 @2xl:grid-cols-2">
              <Address name={t("myApps.fields.install_url")} url={revision().install_url} />
              <Address name={t("myApps.fields.webhook_url")} url={revision().webhook_url} />
              <Address name={t("myApps.fields.support_email")} url={revision().support_email} />
              <For
                each={[
                  { name: t("apps.website"), url: revision().website },
                  { name: t("apps.privacyFact"), url: revision().privacy_url },
                ]}
              >
                {({ name, url }) => (
                  <div>
                    <dt class="text-xs text-muted-foreground">{name}</dt>
                    <dd class="text-sm wrap-anywhere">
                      <a class={linkClass} href={url} target="_blank" rel="noopener noreferrer">
                        {url}
                      </a>
                    </dd>
                  </div>
                )}
              </For>
            </dl>
            <div class="flex flex-wrap gap-2 border-t border-border pt-4">
              <Show when={props.view === "waiting"}>
                <Button variant="confirm" onClick={() => props.onDeed("list")}>
                  {t("platformApps.list")}
                </Button>
                <Button onClick={() => props.onDeed("return")}>{t("platformApps.return")}</Button>
              </Show>
              <Show
                when={props.app.suspended}
                fallback={
                  <Button
                    variant="danger"
                    category="secondary"
                    onClick={() => props.onDeed("suspend")}
                  >
                    {t("platformApps.suspend")}
                  </Button>
                }
              >
                <Button onClick={() => props.onDeed("allow")}>{t("platformApps.allow")}</Button>
              </Show>
            </div>
          </div>
        </Card>
      )}
    </Show>
  );
}

function Decide(props: { app: PlatformApp; deed: Deed; onDone: () => void; onClose: () => void }) {
  const [reason, setReason] = createSignal("");
  const asks = () => props.deed === "return" || props.deed === "suspend";
  const decide = createMutation(() => ({
    mutationFn: () => {
      const params = { path: { id: props.app.id } };
      const why = asks() ? reason().trim() : null;
      return props.deed === "list" || props.deed === "return"
        ? unwrap(
            api.POST("/admin/v1/platform/apps/{id}/decision", {
              params,
              body: {
                revision_id: props.app.waiting?.id ?? "",
                list: props.deed === "list",
                reason: why,
              },
            }),
          )
        : unwrap(
            api.PUT("/admin/v1/platform/apps/{id}/suspension", { params, body: { reason: why } }),
          );
    },
    onSuccess: props.onDone,
  }));
  return (
    <form
      class="flex flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        decide.mutate();
      }}
    >
      <Show when={asks()}>
        <TextField
          multiline
          label={t("platformApps.reason")}
          description={t("platformApps.reasonHint")}
          value={reason()}
          onChange={setReason}
          maxLength={500}
          required
        />
      </Show>
      <Show when={decide.error}>
        <Alert tone="error">{errorMessage(decide.error)}</Alert>
      </Show>
      <div class="flex justify-end gap-2">
        <Button onClick={props.onClose}>{t("common.cancel")}</Button>
        <Button
          type="submit"
          variant={props.deed === "suspend" ? "danger" : "confirm"}
          loading={decide.isPending}
          disabled={asks() && reason().trim() === ""}
        >
          {t(`platformApps.${props.deed}`)}
        </Button>
      </div>
    </form>
  );
}

/** Superadmin: which apps may be in the catalog of every shop. */
export default function PlatformApps() {
  const qc = useQueryClient();
  const me = useMe();
  const allowed = () => me.data?.is_superadmin === true;
  const [view, setView] = createSignal<View>("waiting");
  const [deciding, setDeciding] = createSignal<{ app: PlatformApp; deed: Deed }>();
  const key = () => ["platform-apps", claims()?.sub];
  const apps = createQuery(() => ({
    queryKey: key(),
    queryFn: () => unwrap(api.GET("/admin/v1/platform/apps")),
    enabled: allowed(),
  }));
  const rows = (of: View) => apps.data?.items.filter(belongs[of]) ?? [];

  return (
    <div class="max-w-4xl">
      <PageHeader title={t("nav.platformApps")} description={t("platformApps.lead")} />
      <QueryState query={me}>
        {() => (
          <Show
            when={allowed()}
            fallback={
              <PermissionDenied
                title={t("common.forbiddenTitle")}
                description={t("errors.not_a_superadmin")}
              />
            }
          >
            <SegmentedControl
              hideLabel
              label={t("jobs.status")}
              value={view()}
              options={VIEWS.map((v) => ({
                value: v,
                label: `${t(`platformApps.views.${v}`)} (${rows(v).length})`,
              }))}
              onChange={(v) => setView(VIEWS.find((known) => known === v) ?? "waiting")}
            />
            <QueryState query={apps}>
              {() => (
                <div class="mt-4 flex flex-col gap-4">
                  <For
                    each={rows(view())}
                    fallback={
                      <EmptyState
                        icon="apps"
                        title={t("platformApps.empty")}
                        description={t("platformApps.emptyDesc")}
                      />
                    }
                  >
                    {(app) => (
                      <AppCard
                        app={app}
                        view={view()}
                        onDeed={(deed) => setDeciding({ app, deed })}
                      />
                    )}
                  </For>
                </div>
              )}
            </QueryState>
          </Show>
        )}
      </QueryState>
      <Dialog
        open={deciding() !== undefined}
        onOpenChange={(open) => !open && setDeciding(undefined)}
        size="sm"
        title={t(`platformApps.titles.${deciding()?.deed ?? "list"}`, {
          name: (deciding()?.app.waiting ?? deciding()?.app.listed)?.name ?? "",
        })}
        description={t(`platformApps.explains.${deciding()?.deed ?? "list"}`)}
      >
        <Show when={deciding()} keyed>
          {(d) => (
            <Decide
              app={d.app}
              deed={d.deed}
              onClose={() => setDeciding(undefined)}
              onDone={() => {
                setDeciding(undefined);
                showToast({ title: t("platformApps.done"), closeLabel: t("common.close") });
                void qc.invalidateQueries({ queryKey: key() });
              }}
            />
          )}
        </Show>
      </Dialog>
    </div>
  );
}
