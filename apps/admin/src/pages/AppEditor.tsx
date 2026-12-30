import {
  Alert,
  Badge,
  Button,
  Card,
  ConfirmDialog,
  Dialog,
  FieldGroup,
  linkClass,
  PermissionDenied,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { A, useNavigate, useParams } from "@solidjs/router";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, Show } from "solid-js";
import { ContentAsset } from "../components/ContentAsset.tsx";
import { EventFields } from "../components/EventFields.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { SaveBar } from "../components/SaveBar.tsx";
import { ScopeFields } from "../components/ScopeFields.tsx";
import { CopyField } from "../components/Secret.tsx";
import { errorMessage, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { type Access, accessOf, scopesOf } from "../lib/api-keys.ts";
import { type AppCategory, CATEGORIES, developerState, useMyApps } from "../lib/apps.ts";
import { EVENTS } from "../lib/events.ts";
import { tenantKey, useMembership } from "../lib/me.ts";

type MyApp = Schemas["MyApp"];
type Draft = Schemas["AppDraft"];
type SecretKind = Schemas["AppSecretKind"];
type Texts = Omit<Draft, "category" | "scopes" | "events" | "icon_asset_id">;
interface Shown {
  title: string;
  id?: string;
  client?: string;
  signing?: string;
}

const EMPTY: Texts = {
  name: "",
  tagline: "",
  description: "",
  website: "",
  support_email: "",
  privacy_url: "",
  install_url: "",
  webhook_url: "",
};

function Form(props: { app?: MyApp; onSaved: (app: MyApp, secrets?: Shown) => void }) {
  const latest = props.app?.latest;
  const [texts, setTexts] = createSignal<Texts>(
    latest
      ? (Object.fromEntries(
          Object.keys(EMPTY).map((key) => [key, latest[key as keyof Texts]]),
        ) as Texts)
      : EMPTY,
  );
  const [category, setCategory] = createSignal<AppCategory>(latest?.category ?? "orders");
  const [icon, setIcon] = createSignal(latest?.icon_asset_id ?? "");
  const [access, setAccess] = createSignal<Access>(accessOf(latest?.scopes ?? []));
  const [events, setEvents] = createSignal<string[]>(latest?.events ?? []);

  const save = createMutation(() => ({
    mutationFn: async () => {
      const body: Draft = {
        ...texts(),
        category: category(),
        icon_asset_id: icon() || null,
        scopes: scopesOf(access()),
        events: EVENTS.filter((e) => events().includes(e)),
      };
      if (props.app) {
        const params = { header: tenantHeader(), path: { id: props.app.id } };
        const app = await unwrap(api.PUT("/admin/v1/my-apps/{id}", { params, body }));
        return { app };
      }
      const made = await unwrap(
        api.POST("/admin/v1/my-apps", { params: { header: tenantHeader() }, body }),
      );
      return {
        app: made.app,
        secrets: {
          title: t("myApps.registered"),
          id: made.app.id,
          client: made.client_secret,
          signing: made.signing_secret,
        },
      };
    },
    onSuccess: ({ app, secrets }) => props.onSaved(app, secrets),
    onError: (err) => {
      const field = err instanceof ApiError ? err.field : undefined;
      if (field) document.querySelector<HTMLElement>(`[name="${field}"]`)?.focus();
    },
  }));
  const refused = (field: string) =>
    save.error instanceof ApiError && save.error.field === field
      ? errorMessage(save.error)
      : undefined;
  const elsewhere = () => {
    const field = save.error instanceof ApiError ? save.error.field : undefined;
    return save.error && !(field && field in EMPTY) ? errorMessage(save.error) : undefined;
  };
  const Text = (field: {
    name: keyof Texts;
    max: number;
    type?: "url" | "email";
    multiline?: boolean;
  }) => (
    <TextField
      name={field.name}
      label={t(`myApps.fields.${field.name}`)}
      description={t(`myApps.hints.${field.name}`)}
      type={field.type}
      placeholder={field.type === "url" ? "https://" : undefined}
      multiline={field.multiline}
      rows={7}
      maxLength={field.max}
      value={texts()[field.name]}
      onChange={(value) => setTexts((all) => ({ ...all, [field.name]: value }))}
      error={refused(field.name)}
      required
    />
  );

  return (
    <form
      class="flex min-w-0 flex-col gap-4"
      onSubmit={(e) => {
        e.preventDefault();
        save.mutate();
      }}
    >
      <Card labelledBy="app-listing" title={t("myApps.listing")}>
        <div class="flex flex-col gap-5">
          <Text name="name" max={40} />
          <Text name="tagline" max={90} />
          <Text name="description" max={2000} multiline />
          <SelectField
            label={t("apps.category")}
            value={category()}
            options={CATEGORIES.map((c) => ({ value: c, label: t(`apps.categories.${c}`) }))}
            onChange={(value) => setCategory(CATEGORIES.find((c) => c === value) ?? "other")}
          />
          <ContentAsset label={t("myApps.icon")} value={icon()} onChange={setIcon} />
          <div class="grid gap-5 @2xl:grid-cols-2">
            <Text name="website" max={2048} type="url" />
            <Text name="support_email" max={254} type="email" />
          </div>
          <Text name="privacy_url" max={2048} type="url" />
        </div>
      </Card>
      <Card labelledBy="app-connection" title={t("myApps.connection")}>
        <div class="flex flex-col gap-5">
          <Text name="install_url" max={2048} type="url" />
          <Text name="webhook_url" max={2048} type="url" />
        </div>
      </Card>
      <Card>
        <div class="flex flex-col gap-5">
          <ScopeFields access={access()} onChange={setAccess} />
          <FieldGroup legend={t("myApps.events")} description={t("myApps.eventsHint")}>
            <EventFields types={EVENTS} chosen={events()} onChange={setEvents} />
          </FieldGroup>
        </div>
      </Card>
      <Show when={props.app?.latest.state === "in_review"}>
        <Alert tone="info">{t("myApps.saveTakesBack")}</Alert>
      </Show>
      <Show when={elsewhere()}>
        <Alert tone="error">{elsewhere()}</Alert>
      </Show>
      <SaveBar>
        <Button
          type="submit"
          variant="confirm"
          loading={save.isPending}
          disabled={scopesOf(access()).length === 0}
        >
          {t(props.app ? "common.save" : "myApps.register")}
        </Button>
        <Show when={scopesOf(access()).length === 0}>
          <span class="text-sm text-muted-foreground">{t("myApps.needsScope")}</span>
        </Show>
      </SaveBar>
    </form>
  );
}

function Side(props: { app: MyApp; onSecret: (shown: Shown) => void }) {
  const qc = useQueryClient();
  const [replacing, setReplacing] = createSignal<SecretKind>();
  const path = () => ({ header: tenantHeader(), path: { id: props.app.id } });
  const failed = (err: unknown) =>
    showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
  const submit = createMutation(() => ({
    mutationFn: () => unwrap(api.POST("/admin/v1/my-apps/{id}/submit", { params: path() })),
    onSuccess: () => qc.invalidateQueries({ queryKey: tenantKey("my-apps") }),
    onError: failed,
  }));
  const replace = createMutation(() => ({
    mutationFn: async (kind: SecretKind): Promise<Shown> => {
      const { secret } = await unwrap(
        api.POST("/admin/v1/my-apps/{id}/secrets", { params: path(), body: { kind } }),
      );
      return { title: t(`myApps.secrets.${kind}`), [kind]: secret };
    },
    onSuccess: (shown) => {
      setReplacing(undefined);
      props.onSecret(shown);
    },
    onError: (err) => {
      setReplacing(undefined);
      failed(err);
    },
  }));
  const state = () => props.app.latest.state;
  const story = () => {
    if (props.app.suspended) return t("myApps.story.suspended", { reason: props.app.suspended });
    if (state() === "returned") return props.app.latest.reason ?? "";
    if (state() === "draft" && props.app.listed) return t("myApps.story.changed");
    return t(`myApps.story.${state()}`);
  };
  return (
    <aside class="flex min-w-0 flex-col gap-4">
      <Card
        labelledBy="app-state"
        title={t("myApps.state")}
        actions={
          <Badge tone={developerState(props.app).tone}>{developerState(props.app).label}</Badge>
        }
      >
        <div class="flex flex-col items-start gap-4 text-sm">
          <p class="wrap-anywhere whitespace-pre-line">{story()}</p>
          <Show when={!props.app.suspended && (state() === "draft" || state() === "returned")}>
            <Button loading={submit.isPending} onClick={() => submit.mutate()}>
              {t("myApps.submit")}
            </Button>
          </Show>
          <A class={linkClass} href={`/apps/${props.app.slug}`}>
            {t("myApps.tryIt")}
          </A>
        </div>
      </Card>
      <Card labelledBy="app-keys" title={t("myApps.keys")}>
        <div class="flex flex-col gap-4">
          <CopyField label="Client ID" value={props.app.id} />
          <p class="text-sm">{t("myApps.keysDesc")}</p>
          <div class="flex flex-wrap gap-2">
            <Button size="small" onClick={() => setReplacing("client")}>
              {t("myApps.newClient")}
            </Button>
            <Button size="small" onClick={() => setReplacing("signing")}>
              {t("myApps.newSigning")}
            </Button>
          </div>
        </div>
      </Card>
      <ConfirmDialog
        open={replacing() !== undefined}
        onOpenChange={(open) => !open && setReplacing(undefined)}
        title={t(replacing() === "signing" ? "myApps.newSigning" : "myApps.newClient")}
        description={t(
          replacing() === "signing" ? "myApps.newSigningDesc" : "myApps.newClientDesc",
        )}
        confirmLabel={t("myApps.replace")}
        cancelLabel={t("common.cancel")}
        pending={replace.isPending}
        onConfirm={() => {
          const kind = replacing();
          if (kind) replace.mutate(kind);
        }}
      />
    </aside>
  );
}

export default function AppEditor() {
  const params = useParams<{ id: string }>();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { can } = useMembership();
  const [shown, setShown] = createSignal<Shown>();
  const isNew = () => params.id === "new";
  const apps = useMyApps(() => can("admin") && !isNew());
  const app = () => apps.data?.items.find((a) => a.id === params.id);
  const [saved, setSaved] = createSignal<MyApp>();
  const onSaved = async (next: MyApp, secrets?: Shown) => {
    if (secrets) {
      setSaved(next);
      setShown(secrets);
      return;
    }
    await qc.invalidateQueries({ queryKey: tenantKey("my-apps") });
    showToast({ title: t("myApps.saved"), closeLabel: t("common.close") });
  };
  const closeSecrets = () => {
    setShown(undefined);
    const made = saved();
    if (!made) return;
    setSaved(undefined);
    void qc.invalidateQueries({ queryKey: tenantKey("my-apps") });
    navigate(`/settings/developers/apps/${made.id}`, { replace: true });
  };

  return (
    <>
      <PageHeader
        title={isNew() ? t("myApps.register") : (app()?.latest.name ?? t("myApps.title"))}
        description={isNew() ? t("myApps.registerDesc") : undefined}
        back={{ href: "/settings/developers", label: t("nav.developers") }}
      />
      <Show
        when={can("admin")}
        fallback={
          <PermissionDenied
            title={t("common.forbiddenTitle")}
            description={t("common.forbiddenDesc")}
          />
        }
      >
        <Show
          when={!isNew()}
          fallback={
            <div class="max-w-3xl">
              <Form onSaved={onSaved} />
            </div>
          }
        >
          <QueryState query={apps}>
            {() => (
              <Show when={app()} fallback={<Alert tone="error">{t("errors.not_found")}</Alert>}>
                {(found) => (
                  <div class="grid gap-4 @4xl:grid-cols-[minmax(0,1fr)_20rem]">
                    <div class="min-w-0 @max-4xl:order-last">
                      <Show when={found().id} keyed>
                        <Form app={found()} onSaved={onSaved} />
                      </Show>
                    </div>
                    <Side app={found()} onSecret={setShown} />
                  </div>
                )}
              </Show>
            )}
          </QueryState>
        </Show>
      </Show>

      <Dialog
        open={shown() !== undefined}
        onOpenChange={(open) => !open && closeSecrets()}
        title={shown()?.title ?? ""}
        description={t("myApps.shownOnce")}
      >
        <div class="flex flex-col gap-4">
          <Show when={shown()?.id}>{(id) => <CopyField label="Client ID" value={id()} />}</Show>
          <Show when={shown()?.client}>
            {(secret) => (
              <CopyField
                label={t("myApps.secrets.client")}
                value={secret()}
                description={t("myApps.clientUse")}
              />
            )}
          </Show>
          <Show when={shown()?.signing}>
            {(secret) => (
              <CopyField
                label={t("myApps.secrets.signing")}
                value={secret()}
                description={t("myApps.signingUse")}
              />
            )}
          </Show>
          <Alert tone="warning">{t("myApps.keepSecret")}</Alert>
          <div class="flex justify-end">
            <Button variant="confirm" onClick={closeSecrets}>
              {t("developers.stored")}
            </Button>
          </div>
        </div>
      </Dialog>
    </>
  );
}
