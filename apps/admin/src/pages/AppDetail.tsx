import {
  Alert,
  Badge,
  Button,
  Card,
  ConfirmDialog,
  Dialog,
  Icon,
  linkClass,
  showToast,
} from "@platform/ui";
import { useParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, type JSX, Show } from "solid-js";
import { AppAccess } from "../components/AppAccess.tsx";
import { AppIcon } from "../components/AppIcon.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { errorMessage, formatDate, formatDateTime, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { hostsOf } from "../lib/apps.ts";
import { mediaUrl } from "../lib/config.ts";
import { tenantKey, useMembership } from "../lib/me.ts";

type Page = Schemas["AppPage"];

const Outside = (props: { href: string; children: JSX.Element }) => (
  <a
    href={props.href}
    target="_blank"
    rel="noopener noreferrer"
    class={`inline-flex items-center gap-1 wrap-anywhere ${linkClass}`}
  >
    {props.children}
    <Icon name="external-link" size={14} />
  </a>
);

function Consent(props: { page: Page; onClose: () => void }) {
  const qc = useQueryClient();
  const offered = () => props.page.offered;
  const agree = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/apps/{slug}/installation", {
          params: { header: tenantHeader(), path: { slug: props.page.slug } },
          body: { revision_id: offered().id },
        }),
      ),
    onSuccess: (next) => location.assign(next.url),
    onError: () => void qc.invalidateQueries({ queryKey: tenantKey("apps") }),
  }));
  return (
    <div class="flex flex-col gap-5">
      <Show when={!props.page.listed}>
        <Alert tone="warning">{t("apps.notReviewed")}</Alert>
      </Show>
      <AppAccess asks={offered()} agreed={props.page.installation?.agreed} />
      <p class="text-sm">
        {t("apps.whatNext", { host: hostsOf(offered())[0] ?? "" })}{" "}
        <a href={offered().privacy_url} target="_blank" rel="noopener noreferrer" class={linkClass}>
          {t("apps.privacy")}
        </a>
      </p>
      <Show when={agree.error}>
        <Alert tone="error">{errorMessage(agree.error)}</Alert>
      </Show>
      <div class="flex flex-wrap justify-end gap-2">
        <Button onClick={props.onClose}>{t("common.cancel")}</Button>
        <Button
          variant="confirm"
          loading={agree.isPending || agree.isSuccess}
          onClick={() => agree.mutate()}
        >
          {t(props.page.installation ? "apps.agree" : "apps.agreeAndInstall")}
        </Button>
      </div>
    </div>
  );
}

function State(props: { page: Page; editable: boolean; onOpen: () => void }) {
  const installation = () => props.page.installation;
  const open = (label: string) => (
    <Show when={props.editable}>
      <Button variant="confirm" onClick={props.onOpen}>
        {label}
      </Button>
    </Show>
  );
  return (
    <Show
      when={!props.page.suspended}
      fallback={
        <Alert tone="error" title={t("apps.suspendedTitle")}>
          {t(installation() ? "apps.suspendedInstalled" : "apps.suspendedDesc")}
        </Alert>
      }
    >
      <Show when={installation()?.asks_again}>
        <Alert tone="turn" title={t("apps.asksTitle")} actions={open(t("apps.review"))}>
          {t("apps.asksDesc")}
        </Alert>
      </Show>
      <Show when={installation() && !installation()?.asks_again && !installation()?.connected}>
        <Alert tone="turn" title={t("apps.unfinishedTitle")} actions={open(t("apps.finish"))}>
          {t("apps.unfinishedDesc")}
        </Alert>
      </Show>
    </Show>
  );
}

const Facts = (props: { children: JSX.Element }) => (
  <dl class="flex flex-col gap-3 text-sm [&_dt]:text-xs [&_dt]:text-muted-foreground">
    {props.children}
  </dl>
);

const Fact = (props: { name: string; children: JSX.Element }) => (
  <div>
    <dt>{props.name}</dt>
    <dd class="wrap-anywhere">{props.children}</dd>
  </div>
);

function Detail(props: { page: Page; editable: boolean; onOpen: () => void }) {
  const app = () => props.page.offered;
  const shown = () => props.page.installation?.agreed ?? app();
  return (
    <div class="grid gap-4 @4xl:grid-cols-[minmax(0,1fr)_20rem]">
      <div class="flex min-w-0 flex-col gap-4">
        <State {...props} />
        <Card>
          <div class="flex gap-4">
            <AppIcon
              large
              category={app().category}
              picture={app().icon_key ? mediaUrl(app().icon_key ?? "") : undefined}
            />
            <p class="min-w-0 text-sm wrap-anywhere whitespace-pre-line">{app().description}</p>
          </div>
        </Card>
        <Card
          labelledBy="app-access"
          title={t(props.page.installation ? "apps.mayNow" : "apps.wants")}
        >
          <AppAccess asks={shown()} />
        </Card>
      </div>
      <aside class="flex min-w-0 flex-col gap-4">
        <Show when={props.page.installation}>
          {(i) => (
            <Card labelledBy="app-installed" title={t("apps.installed")}>
              <Facts>
                <Fact name={t("apps.since")}>{formatDate(i().installed_at)}</Fact>
                <Show when={i().installed_by}>
                  {(who) => <Fact name={t("apps.agreedBy")}>{who()}</Fact>}
                </Show>
                <Fact name={t("apps.lastUsed")}>
                  {i().last_used_at
                    ? formatDateTime(i().last_used_at ?? "")
                    : t("developers.neverUsed")}
                </Fact>
              </Facts>
            </Card>
          )}
        </Show>
        <Card labelledBy="app-maker" title={t("apps.maker")}>
          <Facts>
            <Fact name={t("apps.website")}>
              <Outside href={app().website}>{new URL(app().website).host}</Outside>
            </Fact>
            <Fact name={t("apps.support")}>
              <a class={linkClass} href={`mailto:${app().support_email}`}>
                {app().support_email}
              </a>
            </Fact>
            <Fact name={t("apps.privacyFact")}>
              <Outside href={app().privacy_url}>{t("apps.privacy")}</Outside>
            </Fact>
          </Facts>
          <p class="mt-4 text-xs text-muted-foreground">
            {t(props.page.listed ? "apps.checked" : "apps.notReviewed")}
          </p>
        </Card>
      </aside>
    </div>
  );
}

export default function AppDetail() {
  const params = useParams<{ slug: string }>();
  const qc = useQueryClient();
  const { can } = useMembership();
  const [agreeing, setAgreeing] = createSignal(false);
  const [removing, setRemoving] = createSignal(false);
  const page = createQuery(() => ({
    queryKey: tenantKey("apps", params.slug),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/apps/{slug}", {
          params: { header: tenantHeader(), path: { slug: params.slug } },
        }),
      ),
  }));
  const name = () => page.data?.offered.name ?? "";
  const uninstall = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.DELETE("/admin/v1/apps/{slug}/installation", {
          params: { header: tenantHeader(), path: { slug: params.slug } },
        }),
      ),
    onSuccess: async () => {
      setRemoving(false);
      showToast({ title: t("apps.uninstalled"), closeLabel: t("common.close") });
      await qc.invalidateQueries({ queryKey: tenantKey("apps") });
    },
    onError: (err) => {
      setRemoving(false);
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
    },
  }));

  return (
    <>
      <PageHeader
        title={name() || t("nav.apps")}
        back={{ href: "/apps", label: t("nav.apps") }}
        description={
          <Show when={page.data}>
            {(p) => (
              <span class="flex flex-wrap items-center gap-x-2 gap-y-1">
                {p().offered.tagline}
                <Show when={p().installation && !p().suspended}>
                  <Badge tone="success">{t("apps.installed")}</Badge>
                </Show>
                <Show when={!p().listed}>
                  <Badge tone="neutral">{t("apps.onlyHere")}</Badge>
                </Show>
              </span>
            )}
          </Show>
        }
        actions={
          <Show when={page.data && can("admin")}>
            <Show
              when={page.data?.installation}
              fallback={
                <Show when={!page.data?.suspended}>
                  <Button variant="confirm" icon="plus" onClick={() => setAgreeing(true)}>
                    {t("apps.install")}
                  </Button>
                </Show>
              }
            >
              <Button icon="disconnect" onClick={() => setRemoving(true)}>
                {t("apps.uninstall")}
              </Button>
            </Show>
          </Show>
        }
      />
      <Show when={page.data && !can("admin")}>
        <Alert tone="info" class="mb-4">
          {t("apps.adminOnly")}
        </Alert>
      </Show>
      <QueryState query={page}>
        {() => (
          <Show when={page.data}>
            {(p) => (
              <>
                <Detail page={p()} editable={can("admin")} onOpen={() => setAgreeing(true)} />
                <Dialog
                  open={agreeing()}
                  onOpenChange={setAgreeing}
                  title={t(p().installation ? "apps.consentAgain" : "apps.consent", {
                    name: name(),
                  })}
                  description={t("apps.consentDesc")}
                >
                  <Consent page={p()} onClose={() => setAgreeing(false)} />
                </Dialog>
              </>
            )}
          </Show>
        )}
      </QueryState>
      <ConfirmDialog
        open={removing()}
        onOpenChange={setRemoving}
        title={t("apps.uninstallTitle", { name: name() })}
        description={t("apps.uninstallDesc")}
        confirmLabel={t("apps.uninstall")}
        cancelLabel={t("common.cancel")}
        danger
        pending={uninstall.isPending}
        onConfirm={() => uninstall.mutate()}
      />
    </>
  );
}
