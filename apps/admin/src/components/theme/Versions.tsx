import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Card,
  Collapse,
  Dialog,
  Icon,
  linkClass,
  Menu,
  type MenuItem,
  Spinner,
} from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { createMemo, For, Index, Show } from "solid-js";
import { formatDateTime, t } from "../../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { tenantKey } from "../../lib/me.ts";
import {
  aiReview,
  codeOpens,
  componentsPage,
  PENDING,
  parseReport,
  runTone,
  statusTone,
} from "../../lib/themes.ts";
import { QueryState, Th, tableClass, tdClass } from "../Page.tsx";
import { VersionChanges } from "../ThemeAiEditor.tsx";

type Version = Schemas["RevisionSummary"];

export interface VersionActions {
  onPreview: (version: Version) => void;
  onPublish: (version: Version) => void;
  onChecks: (version: Version) => void;
}

const pendingText = (r: Version) =>
  t(r.change === "tokens" ? "themes.pendingShortText" : "themes.pendingText");
const versionName = (r: Version) => t("themes.version", { number: r.number });
const changeName = (r: Version) => t(`themes.changes.${r.change as "fork"}`);
export const publishable = (r: Version) =>
  !r.active && (r.status === "ready" || r.status === "superseded");

export function CommitLine(props: { commit: Schemas["GithubCommit"] | null | undefined }) {
  return (
    <Show when={props.commit}>
      {(commit) => (
        <p class="text-sm wrap-anywhere">
          <a href={commit().url} target="_blank" rel="noopener noreferrer" class={linkClass}>
            {commit().message || commit().sha.slice(0, 7)}
            <span class="sr-only"> ({t("themeGithub.newWindow")})</span>
          </a>
          <span class="text-muted-foreground">
            {" · "}
            {commit().author || t("themeGithub.fromShop")}
          </span>
        </p>
      )}
    </Show>
  );
}

export function NewVersion(
  props: VersionActions & { version: Version; loadingPreview: boolean; canPublish: boolean },
) {
  const r = () => props.version;
  const state = () => {
    if (PENDING.has(r().status)) return "pending";
    return r().status === "failed" ? "failed" : "ready";
  };
  return (
    <Card id="new-version" class="scroll-mt-4" aria-label={t("themes.newVersion")}>
      <div class="flex flex-wrap items-start justify-between gap-x-6 gap-y-3">
        <div class="flex min-w-0 flex-col gap-1">
          <h2 class="flex items-center gap-2 text-base font-semibold text-heading">
            <Show when={state() !== "pending"}>
              <Icon
                name={state() === "failed" ? "error" : "check-circle"}
                class={state() === "failed" ? "text-error-600" : "text-success-600"}
              />
            </Show>
            {t(`themes.${state()}Title`, { number: r().number })}
          </h2>
          <p class="figures text-sm text-muted-foreground">
            {changeName(r())} · {formatDateTime(r().created_at)}
          </p>
          <Show when={r().note}>
            <p class="max-w-prose text-sm wrap-anywhere">{r().note}</p>
          </Show>
          <CommitLine commit={r().github} />
          <Show
            when={state() === "pending"}
            fallback={<p class="max-w-prose text-sm">{t(`themes.${state()}Text`)}</p>}
          >
            <p role="status" class="flex max-w-prose items-start gap-2 text-sm">
              <span class="mt-1">
                <Spinner size="sm" />
              </span>
              {pendingText(r())}
            </p>
          </Show>
        </div>
        <div class="flex flex-wrap gap-2 empty:hidden">
          <Show when={state() !== "pending"}>
            <Button
              category={state() === "failed" ? "primary" : "tertiary"}
              onClick={() => props.onChecks(r())}
            >
              {t(state() === "failed" ? "themes.seeWhy" : "themes.showChecks")}
            </Button>
          </Show>
          <Show when={state() === "ready"}>
            <Button loading={props.loadingPreview} onClick={() => props.onPreview(r())}>
              {t("themes.preview")}
            </Button>
            <Show when={props.canPublish}>
              <Button variant="confirm" onClick={() => props.onPublish(r())}>
                {t("themes.publish")}
              </Button>
            </Show>
          </Show>
        </div>
      </div>
    </Card>
  );
}

function VersionStatus(props: { version: Version; waiting: Version | undefined }) {
  return (
    <Show
      when={props.version.status === "ready" && props.version.id !== props.waiting?.id}
      fallback={
        <Badge tone={statusTone(props.version.status)}>
          {t(`themes.statuses.${props.version.status as "ready"}`)}
        </Badge>
      }
    >
      <Badge>{t("themes.notPublished")}</Badge>
    </Show>
  );
}

export function VersionHistory(
  props: VersionActions & {
    versions: readonly Version[];
    waiting: Version | undefined;
    runs: readonly Schemas["AiThemeRunSummary"][];
    canManage: boolean;
    onDownload: (version: Version) => void;
    onCode: (version: Version) => void;
  },
) {
  const inReview = (r: Version) => {
    const state = aiReview(r, props.runs);
    return state === "unknown" ? undefined : state;
  };
  const actions = (r: Version): MenuItem[] => [
    ...(r.artifact_id ? [{ label: t("themes.preview"), onSelect: () => props.onPreview(r) }] : []),
    ...(props.canManage && publishable(r) && !aiReview(r, props.runs)
      ? [
          {
            label: t(r.status === "ready" ? "themes.publish" : "themes.rollback"),
            onSelect: () => props.onPublish(r),
          },
        ]
      : []),
    {
      label: t(r.status === "failed" ? "themes.seeWhy" : "themes.showChecks"),
      onSelect: () => props.onChecks(r),
    },
    ...(props.canManage && codeOpens(r, props.runs)
      ? [
          {
            label: t("themes.code.openVersion"),
            separatorBefore: true,
            onSelect: () => props.onCode(r),
          },
        ]
      : []),
    ...(props.canManage && r.has_source
      ? [
          {
            label: t("themes.download"),
            icon: "download" as const,
            onSelect: () => props.onDownload(r),
          },
        ]
      : []),
  ];
  const wide = "hidden @2xl:table-cell";
  return (
    <section aria-label={t("themes.history")} class="rounded-lg border border-border px-4 py-2">
      <Collapse summary={t("themes.showHistory", { count: props.versions.length })}>
        <div class="-mx-4 -mb-2 -ml-9 border-t border-border">
          <table class={tableClass} aria-label={t("themes.history")}>
            <thead>
              <tr>
                <Th>{t("themes.look")}</Th>
                <Th class={wide}>{t("themes.change")}</Th>
                <Th>{t("themes.status")}</Th>
                <Th class={wide}>{t("themes.created")}</Th>
                <Th srOnly>{t("common.actions")}</Th>
              </tr>
            </thead>
            <tbody>
              <Index each={props.versions}>
                {(r) => (
                  <tr class="hover:bg-subtle">
                    <td class={tdClass}>
                      <span class="font-semibold text-heading">{versionName(r())}</span>
                      <Show when={r().note}>
                        <span class="block max-w-prose text-sm wrap-anywhere">{r().note}</span>
                      </Show>
                      <span class="figures block text-xs text-muted-foreground @2xl:hidden">
                        {changeName(r())}
                        <br />
                        {formatDateTime(r().created_at)}
                      </span>
                    </td>
                    <td class={`${tdClass} ${wide}`}>
                      {changeName(r())}
                      <CommitLine commit={r().github} />
                    </td>
                    <td class={tdClass}>
                      <Show
                        when={inReview(r())}
                        fallback={<VersionStatus version={r()} waiting={props.waiting} />}
                      >
                        {(state) => (
                          <Badge tone={runTone(state())}>
                            {t(`themes.ai.statuses.${state() as "succeeded"}`)}
                          </Badge>
                        )}
                      </Show>
                    </td>
                    <td class={`${tdClass} ${wide} figures text-muted-foreground`}>
                      {formatDateTime(r().created_at)}
                    </td>
                    <td class={`${tdClass} w-10 pl-0 text-right`}>
                      <Menu
                        triggerLabel={`${t("common.actions")}: ${versionName(r())}`}
                        trigger={<Icon name="ellipsis_v" />}
                        triggerClass={buttonClass({
                          category: "tertiary",
                          size: "small",
                          iconOnly: true,
                        })}
                        items={actions(r())}
                      />
                    </td>
                  </tr>
                )}
              </Index>
            </tbody>
          </table>
        </div>
      </Collapse>
    </section>
  );
}

export function ChecksDialog(props: {
  version: Version | undefined;
  waiting: Version | undefined;
  onClose: () => void;
}) {
  const detail = createQuery(() => ({
    queryKey: tenantKey("theme-revision", props.version?.id, props.version?.status),
    enabled: Boolean(props.version),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/themes/revisions/{id}", {
          params: { header: tenantHeader(), path: { id: props.version?.id ?? "" } },
        }),
      ),
  }));
  return (
    <Dialog
      open={Boolean(props.version)}
      onOpenChange={(open) => !open && props.onClose()}
      title={t("themes.report", { number: props.version?.number ?? 0 })}
      closeLabel={t("common.close")}
    >
      <div class="pb-2">
        <QueryState query={detail}>
          {(d) => <Report detail={d} waiting={props.waiting} />}
        </QueryState>
      </div>
    </Dialog>
  );
}

const STEPS = ["lint", "typecheck", "build", "budget", "smoke", "functional"] as const;
const SHOTS = [
  "home-mobile",
  "home-desktop",
  "category-mobile",
  "category-desktop",
  "product-mobile",
  "product-desktop",
] as const;

const stepName = (name: string, short: boolean) => {
  if (short && name === "budget") return t("themes.stepNames.budgetShort");
  const known = STEPS.find((s) => s === name);
  return known ? t(`themes.stepNames.${known}`) : name;
};
const shotName = (name: string) => {
  const known = SHOTS.find((s) => s === name);
  return known ? t(`themes.shots.${known}`) : name;
};

function Report(props: { detail: Schemas["RevisionDetail"]; waiting: Version | undefined }) {
  const r = () => props.detail.revision;
  const report = createMemo(() => parseReport(props.detail.checks));
  const ms = (v: number | null) => (v === null ? "–" : `${Math.round(v)}`);
  return (
    <div class="flex flex-col gap-4">
      <p class="flex flex-wrap items-center gap-2 text-sm">
        <VersionStatus version={r()} waiting={props.waiting} />
        <Show when={report().pipeline === "tokens"}>{t("themes.fastPath")}</Show>
        <Show when={PENDING.has(r().status)}>{pendingText(r())}</Show>
        <Show
          when={!PENDING.has(r().status) && !report().steps.length && !report().failures.length}
        >
          {t("themes.noChecks")}
        </Show>
      </p>
      <Show when={report().failures.length}>
        <Alert tone="error" title={t("themes.failures")}>
          <ul class="list-disc pl-5">
            <For each={report().failures}>
              {(f) => <li class="font-mono text-xs break-words whitespace-pre-wrap">{f}</li>}
            </For>
          </ul>
        </Alert>
      </Show>
      <Show when={report().steps.length}>
        <table class={tableClass} aria-label={t("themes.steps")}>
          <thead>
            <tr>
              <Th>{t("themes.step")}</Th>
              <Th>{t("themes.status")}</Th>
              <Th class="text-right">{t("themes.time")}</Th>
            </tr>
          </thead>
          <tbody>
            <For each={report().steps}>
              {(s) => (
                <tr>
                  <td class={tdClass}>{stepName(s.name, report().pipeline === "tokens")}</td>
                  <td class={tdClass}>
                    <Badge
                      tone={
                        s.status === "passed"
                          ? "success"
                          : s.status === "failed"
                            ? "error"
                            : "neutral"
                      }
                    >
                      {t(`themes.stepStatuses.${s.status}`)}
                    </Badge>
                  </td>
                  <td class={`${tdClass} figures text-right whitespace-nowrap`}>
                    {s.ms === null ? "–" : `${Math.max(1, Math.round(s.ms / 1000))} s`}
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </Show>
      <Show when={props.detail.screenshots.length}>
        <ul class="grid grid-cols-2 gap-3 sm:grid-cols-3" aria-label={t("themes.screenshots")}>
          <For each={props.detail.screenshots}>
            {(s) => (
              <li>
                <a href={s.url} target="_blank" rel="noopener noreferrer" class="block">
                  <img
                    src={s.url}
                    alt=""
                    loading="lazy"
                    class="aspect-[3/4] w-full rounded-md border border-border object-cover object-top"
                  />
                  <span class="mt-1 block text-xs text-muted-foreground">{shotName(s.name)}</span>
                </a>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={report().pages.length}>
        <Collapse summary={t("themes.measured")}>
          <p class="mb-2 text-sm text-muted-foreground">{t("themes.budgetCaption")}</p>
          <section
            aria-label={t("themes.measured")}
            // biome-ignore lint/a11y/noNoninteractiveTabindex: the scrollable region must be reachable by keyboard
            tabIndex={0}
            class="w-0 min-w-full overflow-x-auto rounded-md border border-border"
          >
            <table class={tableClass} aria-label={t("themes.measured")}>
              <thead>
                <tr>
                  <Th>{t("themes.page")}</Th>
                  <Th class="text-right">LCP ms</Th>
                  <Th class="text-right">TBT ms</Th>
                  <Th class="text-right">CLS</Th>
                  <Th class="text-right">JS kB</Th>
                  <Th class="text-right">{t("themes.jsRum")}</Th>
                  <Th class="text-right">{t("themes.calls")}</Th>
                  <Th>axe</Th>
                </tr>
              </thead>
              <tbody>
                <For each={report().pages}>
                  {(p) => (
                    <tr classList={{ "text-error-700": p.failures.length > 0 }}>
                      <Show
                        when={componentsPage(p.path)}
                        fallback={<td class={`${tdClass} font-mono text-xs`}>{p.path}</td>}
                      >
                        {(page) => (
                          <td class={`${tdClass} min-w-48`}>
                            {t("themes.componentsPage", { page: page() })}
                          </td>
                        )}
                      </Show>
                      <td class={`${tdClass} figures text-right`}>{ms(p.lcpMs)}</td>
                      <td class={`${tdClass} figures text-right`}>{ms(p.tbtMs)}</td>
                      <td class={`${tdClass} figures text-right`}>
                        {p.cls === null ? "–" : p.cls.toFixed(3)}
                      </td>
                      <td class={`${tdClass} figures text-right`}>{p.jsKb ?? "–"}</td>
                      <td class={`${tdClass} figures text-right`}>{p.jsRumKb ?? "–"}</td>
                      <td class={`${tdClass} figures text-right`}>{p.calls ?? "–"}</td>
                      <td class={tdClass}>{p.axe.length ? p.axe.join(", ") : "0"}</td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </section>
        </Collapse>
      </Show>
      <Show when={r().parent_id && r().has_source}>
        <VersionChanges id={r().id} />
      </Show>
    </div>
  );
}
