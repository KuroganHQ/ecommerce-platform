import {
  Badge,
  Button,
  buttonClass,
  Card,
  EmptyState,
  ErrorState,
  Icon,
  linkClass,
  Menu,
  showToast,
} from "@platform/ui";
import { A, useLocation, useNavigate, useSearchParams } from "@solidjs/router";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, Show } from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { LiveShop } from "../components/theme/LiveShop.tsx";
import { PresetGallery } from "../components/theme/PresetGallery.tsx";
import { PreviewFrame, previewLink } from "../components/theme/Preview.tsx";
import { PublishDialog } from "../components/theme/PublishDialog.tsx";
import {
  ChecksDialog,
  NewVersion,
  publishable,
  VersionHistory,
} from "../components/theme/Versions.tsx";
import { errorMessage, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { designRequest } from "../lib/assistant.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useMarkets, useThemeAiRuns, useThemePresets, useThemeVersions } from "../lib/queries.ts";
import { aiReview, newestOther, PENDING, previousVersion, waitingVersion } from "../lib/themes.ts";

type Version = Schemas["RevisionSummary"];

/** An API error with the server's reasons (archive problems come one per line). */
function reasons(e: unknown): string {
  if (
    e instanceof ApiError &&
    e.detail &&
    (e.code === "invalid_archive" || e.code === "builds_in_progress")
  )
    return `${errorMessage(e)}\n${e.detail}`;
  return errorMessage(e);
}

export default function Themes() {
  const qc = useQueryClient();
  const { can, themeGithub } = useMembership();
  const [address, setAddress] = useSearchParams<{ version?: string }>();
  const location = useLocation<{ aiPrompt: unknown; insightId: unknown }>();
  const navigate = useNavigate();
  createEffect(() => {
    if (location.state?.aiPrompt || designRequest())
      navigate("/themes/edit", { replace: true, state: location.state });
  });
  const markets = useMarkets();
  const [error, setError] = createSignal<string>();
  const [publishing, setPublishing] = createSignal<Version>();
  const [checksOf, setChecksOf] = createSignal<string>();
  const [preview, setPreview] = createSignal<{ id: string; number: number; url: string }>();
  const [tried, setTried] = createSignal<string>();
  const [refused, setRefused] = createSignal<string>();

  const list = useThemeVersions();
  const runs = useThemeAiRuns();
  const items = () => list.data?.items ?? [];
  const byId = (id: string | undefined) => items().find((r) => r.id === id);
  const live = createMemo(() => items().find((r) => r.active));
  createEffect(() => {
    const linked = byId(address.version);
    if (!linked) return;
    setChecksOf(linked.id);
    setAddress({ version: undefined }, { replace: true });
  });
  const aiRuns = createMemo(() => (runs.data?.items ?? []).filter((r) => !r.test_goal));
  const waiting = createMemo(() => waitingVersion(items(), aiRuns()));
  const presets = useThemePresets(() => live()?.id);
  const show = (id: string) =>
    requestAnimationFrame(() => document.getElementById(id)?.scrollIntoView({ block: "start" }));
  const refresh = () => qc.invalidateQueries({ queryKey: tenantKey("theme-revisions") });
  const created = async (r: Version) => {
    setError(undefined);
    await refresh();
    show("new-version");
    showToast({ title: t("themes.queued", { number: r.number }), closeLabel: t("common.close") });
  };
  const failed = (e: unknown) => {
    setError(reasons(e));
    show("theme-error");
  };
  const header = () => ({ params: { header: tenantHeader() } });

  const fork = createMutation(() => ({
    mutationFn: () => unwrap(api.POST("/admin/v1/themes/revisions/fork", header())),
    onSuccess: created,
    onError: failed,
  }));
  const reset = createMutation(() => ({
    mutationFn: () => unwrap(api.POST("/admin/v1/themes/revisions/reset", header())),
    onSuccess: created,
    onError: failed,
  }));
  const upload = createMutation(() => ({
    mutationFn: (file: File) =>
      unwrap(
        api.POST("/admin/v1/themes/revisions/upload", {
          params: { header: tenantHeader() },
          body: [],
          // The raw archive is the body (the schema's byte array).
          bodySerializer: () => file,
          headers: { "Content-Type": "application/gzip" },
        }),
      ),
    onSuccess: created,
    onError: failed,
  }));
  const openPreview = createMutation(() => ({
    mutationFn: (v: { id: string; number: number }) =>
      previewLink(v.id).then((link) => ({ id: v.id, number: v.number, url: link.url })),
    onSuccess: (p) => {
      setPreview(p);
      show("theme-preview");
    },
    onError: failed,
  }));
  const tryPreset = createMutation(() => ({
    mutationFn: (preset: string) =>
      unwrap(api.POST("/admin/v1/themes/revisions/preset", { ...header(), body: { preset } })),
    onSuccess: async (r: Version) => {
      setPreview(undefined);
      setTried(r.id);
      await created(r);
    },
    onError: failed,
  }));
  createEffect(() => {
    const version = byId(tried());
    if (!version || PENDING.has(version.status)) return;
    setTried(undefined);
    if (version.status === "ready") openPreview.mutate(version);
  });
  const goBack = () => {
    const previous = previousVersion(items());
    return can("admin") && live()?.change === "preset" && previous
      ? () => setPublishing(previous)
      : undefined;
  };
  const download = createMutation(() => ({
    mutationFn: (id: string) =>
      unwrap(
        api.GET("/admin/v1/themes/revisions/{id}/source", {
          params: { header: tenantHeader(), path: { id } },
        }),
      ),
    onSuccess: (d: Schemas["Download"]) => window.location.assign(d.url),
    onError: failed,
  }));
  const toPublish = (id: string | undefined) => {
    const r = byId(id);
    return can("admin") && r && publishable(r) && !aiReview(r, aiRuns())
      ? () => setPublishing(r)
      : undefined;
  };
  const MARKS = { running: "info", passed: "success", failed: "error" } as const;
  const otherVersion = () => (
    <Show when={newestOther(items(), aiRuns())}>
      {(o) => (
        <div>
          <dt>{t("themes.newestOther")}</dt>
          <dd class="flex flex-col items-start gap-1">
            {t("themes.version", { number: o().version.number })}
            <Badge tone={MARKS[o().mark]}>{t(`themes.ai.marks.${o().mark}`)}</Badge>
            <button
              type="button"
              class={linkClass}
              onClick={() => {
                if (o().next === "checks") setChecksOf(o().version.id);
                else openPreview.mutate(o().version);
              }}
            >
              {t(
                o().next === "preview"
                  ? "themes.preview"
                  : o().mark === "failed"
                    ? "themes.seeWhy"
                    : "themes.showChecks",
              )}
              <span class="sr-only">: {t("themes.version", { number: o().version.number })}</span>
            </button>
          </dd>
        </div>
      )}
    </Show>
  );
  const making = () => fork.isPending || reset.isPending || upload.isPending;
  let fileInput: HTMLInputElement | undefined;

  return (
    <>
      <PageHeader
        title={t("themes.title")}
        description={t("themes.description")}
        actions={
          <Show when={can("admin") && list.isSuccess}>
            <Menu
              triggerLabel={t("common.moreActions")}
              triggerClass={buttonClass()}
              trigger={
                <>
                  {t("common.moreActions")}
                  <Icon name="chevron-down" />
                </>
              }
              items={[
                items().some((r) => r.origin === "custom")
                  ? {
                      label: t("themes.reset"),
                      disabled: making(),
                      onSelect: () => reset.mutate(),
                    }
                  : {
                      label: t("themes.fork"),
                      disabled: making(),
                      onSelect: () => fork.mutate(),
                    },
                {
                  label: t("themes.upload"),
                  icon: "upload",
                  disabled: making(),
                  onSelect: () => fileInput?.click(),
                },
              ]}
            />
            <input
              ref={fileInput}
              type="file"
              accept=".tar.gz,.tgz,application/gzip"
              class="sr-only"
              aria-label={t("themes.uploadLabel")}
              tabIndex={-1}
              onChange={(e) => {
                const f = e.currentTarget.files?.[0];
                if (f) upload.mutate(f);
                e.currentTarget.value = "";
              }}
            />
          </Show>
        }
      />
      <div class="flex flex-col gap-4">
        <div id="theme-error" class="scroll-mt-4 whitespace-pre-line empty:hidden">
          <Show when={error()}>
            <ErrorState title={t("themes.actionFailed")} description={error()} />
          </Show>
        </div>
        {/* Outside QueryState: it builds its children again whenever the polled list changes,
            which would reload the frames and discard an unsaved draft. */}
        <Show when={list.data} fallback={<QueryState query={list}>{() => null}</QueryState>}>
          <Show
            when={items().length}
            fallback={
              <EmptyState
                icon="template"
                title={t("themes.empty")}
                description={t("themes.emptyHint")}
              />
            }
          >
            <Show when={waiting()}>
              {(r) => (
                <NewVersion
                  version={r()}
                  canPublish={can("admin")}
                  loadingPreview={openPreview.isPending}
                  onPreview={openPreview.mutate}
                  onPublish={setPublishing}
                  onChecks={(v) => setChecksOf(v.id)}
                />
              )}
            </Show>
            <Show when={preview()}>
              {(p) => (
                <Preview
                  preview={p()}
                  publish={toPublish(p().id)}
                  onClose={() => setPreview(undefined)}
                />
              )}
            </Show>
            <Show when={live()}>
              {(r) => (
                <LiveShop
                  version={r()}
                  address={markets.data?.shop_url}
                  other={otherVersion()}
                  actions={
                    <>
                      <A
                        href="/themes/edit"
                        class={buttonClass({ variant: waiting() ? "default" : "confirm" })}
                      >
                        <Icon name="flow-ai" />
                        {t("themes.chat.title")}
                      </A>
                      <A href="/themes/look" class={buttonClass()}>
                        {t("themes.tokens")}
                      </A>
                      <Show when={can("admin")}>
                        <A href="/experiments/new" class={buttonClass()}>
                          {t("themes.tryTwo")}
                        </A>
                      </Show>
                    </>
                  }
                />
              )}
            </Show>
            <Show when={presets.data && presets.data.items.length > 1 && presets.data}>
              {(gallery) => (
                <PresetGallery
                  gallery={gallery()}
                  canTry={can("admin")}
                  asked={tryPreset.isPending ? tryPreset.variables : undefined}
                  onTry={tryPreset.mutate}
                  onBack={goBack()}
                />
              )}
            </Show>
            <Show when={themeGithub() && can("admin")}>
              <Card labelledBy="theme-github" title={t("themeGithub.title")}>
                <div class="flex flex-wrap items-center justify-between gap-x-6 gap-y-3">
                  <p class="max-w-prose text-sm text-muted-foreground">
                    {t("themeGithub.cardHint")}
                  </p>
                  <A href="/themes/github" class={buttonClass()}>
                    {t("themeGithub.open")}
                  </A>
                </div>
              </Card>
            </Show>
            <VersionHistory
              versions={items()}
              waiting={waiting()}
              runs={aiRuns()}
              canManage={can("admin")}
              onPreview={openPreview.mutate}
              onPublish={setPublishing}
              onChecks={(v) => setChecksOf(v.id)}
              onDownload={(v) => download.mutate(v.id)}
            />
          </Show>
        </Show>
      </div>
      <ChecksDialog
        version={byId(checksOf())}
        waiting={waiting()}
        onClose={() => setChecksOf(undefined)}
      />
      <PublishDialog
        version={publishing()}
        live={live()}
        refused={refused()}
        onRefused={setRefused}
        onAgain={tryPreset.mutate}
        onClose={() => setPublishing(undefined)}
        onPublished={() => {
          setError(undefined);
          setPreview(undefined);
        }}
        onFailed={failed}
      />
    </>
  );
}

function Preview(props: {
  preview: { number: number; url: string };
  publish: (() => void) | undefined;
  onClose: () => void;
}) {
  const title = () => t("themes.previewOf", { number: props.preview.number });
  return (
    <Card
      id="theme-preview"
      class="scroll-mt-4"
      labelledBy="preview-h"
      title={title()}
      description={t("themes.previewHint")}
      actions={
        <>
          <a
            class={`inline-flex items-center gap-1 text-sm ${linkClass}`}
            href={props.preview.url}
            target="_blank"
            rel="noopener noreferrer"
          >
            {t("themes.openTab")}
            <Icon name="external-link" />
          </a>
          <Button size="small" onClick={() => props.onClose()}>
            {t("common.close")}
          </Button>
          <Show when={props.publish}>
            {(publish) => (
              <Button size="small" variant="confirm" onClick={() => publish()()}>
                {t("themes.publishVersion", { number: props.preview.number })}
              </Button>
            )}
          </Show>
        </>
      }
    >
      <PreviewFrame title={title()} url={props.preview.url} />
    </Card>
  );
}
