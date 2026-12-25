import { Alert, Card, Icon, showToast, TextField } from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { type Accessor, createMemo, createSignal, Show } from "solid-js";
import { ActionButton } from "../components/ActionButton.tsx";
import { assetsQuery, ContentAsset } from "../components/ContentAsset.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { SaveBar } from "../components/SaveBar.tsx";
import { t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, tenantId, unwrap } from "../lib/api.ts";
import { type Beside, useBeside } from "../lib/beside.ts";
import { brandQuery } from "../lib/brand.ts";
import { mediaUrl } from "../lib/config.ts";
import { refusal } from "../lib/content-api.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { tokenGroups } from "../lib/themes.ts";

type Change = { name?: string; logo?: string };

function useHeaderColors() {
  const revisions = createQuery(() => ({
    queryKey: tenantKey("theme-revisions"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/themes/revisions", { params: { header: tenantHeader() } })),
  }));
  const live = () => revisions.data?.items.find((r) => r.active)?.id;
  const theme = createQuery(() => ({
    queryKey: tenantKey("theme-revision", live(), "tokens"),
    enabled: Boolean(live()),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/themes/revisions/{id}", {
          params: { header: tenantHeader(), path: { id: live() ?? "" } },
        }),
      ),
  }));
  return () => {
    const { card, foreground } = tokenGroups(theme.data?.tokens).colors;
    return { "background-color": card ?? "white", color: foreground ?? "black" };
  };
}

export default function Brand() {
  return (
    <>
      <PageHeader title={t("brand.title")} description={t("brand.lead")} />
      <BrandEditor />
    </>
  );
}

export function BrandEditor(props: { beside?: Beside<unknown> }) {
  const qc = useQueryClient();
  const { can, me } = useMembership();
  const brand = createQuery(brandQuery);
  const assets = createQuery(assetsQuery);
  const colors = useHeaderColors();
  const [edits, setEdits] = createSignal<Change>({});
  const [error, setError] = createSignal<string>();
  let logoField: HTMLFieldSetElement | undefined;
  let nameField: HTMLDivElement | undefined;

  const save = createMutation(() => ({
    mutationFn: async (sent: Change) => {
      setError(undefined);
      const header = tenantHeader();
      const key = tenantKey("brand");
      const stored = (field: keyof Change, saved: Schemas["Brand"]) => {
        qc.setQueryData(key, saved);
        setEdits((now) => (now[field] === sent[field] ? { ...now, [field]: undefined } : now));
      };
      if (sent.name !== undefined)
        stored(
          "name",
          await unwrap(
            api.PUT("/admin/v1/brand/name", { params: { header }, body: { name: sent.name } }),
          ),
        );
      if (sent.logo !== undefined)
        stored(
          "logo",
          await unwrap(
            api.PUT("/admin/v1/brand/logo", {
              params: { header },
              body: { logo_asset_id: sent.logo || null },
            }),
          ),
        );
      if (tenantId() === header["X-Tenant-Id"])
        showToast({ title: t("brand.saved"), closeLabel: t("common.close") });
    },
    onSuccess: () => props.beside?.onSaved(),
    onError: (e: unknown) => setError(refusal(e)),
    onSettled: () => me.refetch(),
  }));

  const editor = (saved: Accessor<Schemas["Brand"]>) => {
    const name = () => edits().name ?? saved().name;
    const savedLogo = () => saved().logo_asset_id ?? "";
    const logo = () => edits().logo ?? savedLogo();
    const emailOnly = () => !!savedLogo() && !saved().logo_in_shop && logo() === savedLogo();
    const change = createMemo<Change>(() => ({
      ...(name().trim() !== saved().name && { name: name() }),
      ...(logo() !== savedLogo() && { logo: logo() }),
    }));
    const changed = () => Object.keys(change()).length > 0;
    useBeside(() => props.beside, {
      ready: () => assets.isSuccess,
      unsaved: changed,
      goTo: () =>
        (saved().logo_in_shop
          ? logoField?.querySelector("select")
          : nameField?.querySelector("input")
        )?.focus(),
    });
    const picture = () => assets.data?.items.find((a) => a.id === logo());
    const preparing = () =>
      change().logo !== undefined && !!logo() && picture()?.status !== "ready";
    const shown = () => {
      const variants = emailOnly() ? [] : (picture()?.variants ?? []);
      return (variants.find((v) => v.width >= 480) ?? variants.at(-1))?.key;
    };
    return (
      <div class="grid items-start gap-4 @4xl:grid-cols-2">
        <form
          class="flex min-w-0 flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            if (changed() && !preparing() && !save.isPending) save.mutate(change());
          }}
        >
          <Card>
            <div class="flex flex-col gap-6">
              <div ref={nameField}>
                <TextField
                  label={t("brand.name")}
                  description={t("brand.nameHint")}
                  value={name()}
                  onChange={(v) => setEdits((old) => ({ ...old, name: v }))}
                  maxLength={200}
                  disabled={!can("admin")}
                />
              </div>
              <Show when={emailOnly()}>
                <Alert
                  tone="info"
                  title={t("brand.emailOnly")}
                  actions={
                    <Show when={can("admin")}>
                      <ActionButton
                        pending={save.isPending}
                        off={save.isPending}
                        onClick={() =>
                          save.mutate(
                            { logo: savedLogo() },
                            { onSuccess: () => logoField?.querySelector("select")?.focus() },
                          )
                        }
                      >
                        {t("brand.showInShop")}
                      </ActionButton>
                    </Show>
                  }
                >
                  {t("brand.emailOnlyDesc")}
                </Alert>
              </Show>
              <fieldset ref={logoField} disabled={!can("admin")} class="min-w-0">
                <ContentAsset
                  label={t("brand.logo")}
                  value={logo()}
                  onChange={(v) => setEdits((old) => ({ ...old, logo: v }))}
                />
                <p class="mt-2 text-sm text-muted-foreground">{t("brand.logoHint")}</p>
              </fieldset>
            </div>
          </Card>
          <Show when={error()}>{(message) => <Alert tone="error">{message()}</Alert>}</Show>
          <Show when={can("admin")}>
            <SaveBar>
              <ActionButton
                submit
                pending={save.isPending}
                off={!changed() || preparing() || save.isPending}
              >
                {t("common.save")}
              </ActionButton>
            </SaveBar>
          </Show>
        </form>
        <Card labelledBy="brand-preview" title={t("brand.preview")}>
          <p role="status" class="mb-3 text-sm text-muted-foreground">
            {preparing()
              ? t(picture()?.status === "failed" ? "content.logoFailed" : "content.logoProcessing")
              : t(changed() ? "brand.previewDraft" : "brand.previewLive")}
          </p>
          <div
            data-testid="brand-preview"
            class="flex h-16 items-center gap-3 overflow-hidden rounded-md border border-border px-4"
            style={colors()}
          >
            <Icon name="hamburger" />
            <Show
              when={shown()}
              fallback={<span class="truncate text-2xl font-bold">{name()}</span>}
            >
              {(key) => (
                <img
                  src={mediaUrl(key())}
                  alt={name()}
                  class="h-10 w-auto max-w-60 min-w-0 object-contain object-left"
                />
              )}
            </Show>
            <span class="ml-auto flex shrink-0 gap-3">
              <Icon name="search" />
              <Icon name="user" />
            </span>
          </div>
        </Card>
      </div>
    );
  };

  return (
    <>
      <Show when={!can("admin")}>
        <Alert tone="info" class="mb-4 max-w-2xl">
          {t("emails.adminOnly")}
        </Alert>
      </Show>
      <QueryState query={brand}>{() => null}</QueryState>
      <Show when={brand.data}>{editor}</Show>
    </>
  );
}
