import { Icon, linkClass, Spinner } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { For, type JSX, Show } from "solid-js";
import { t } from "../../../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../../lib/api.ts";
import { tenantKey } from "../../../lib/me.ts";
import {
  type Changes,
  type EditorFile,
  type Match as Found,
  pictureType,
} from "../../../lib/theme-code.ts";
import { QueryState } from "../../Page.tsx";

type Problem = Schemas["CodeProblem"];

const kilobytes = (size: number) => `${Math.max(1, Math.round(size / 1024))} kB`;

export function ChangedFiles(props: { changes: Changes }): JSX.Element {
  return (
    <ul class="max-h-48 list-disc overflow-y-auto pl-5 text-sm">
      <For each={Object.entries(props.changes)}>
        {([path, change]) => (
          <li class="wrap-anywhere">{change ? path : t("themes.code.removed", { path })}</li>
        )}
      </For>
    </ul>
  );
}

export function OpenFiles(props: {
  open: readonly string[];
  files: ReadonlyMap<string, EditorFile>;
  at: string;
  onOpen: (path: string) => void;
  onClose: (path: string) => void;
}) {
  const name = (path: string) => path.split("/").at(-1);
  return (
    <ul
      aria-label={t("themes.code.openFiles")}
      class="flex shrink-0 overflow-x-auto border-b border-border bg-subtle"
    >
      <For each={props.open}>
        {(path) => (
          <li
            class="flex shrink-0 items-center border-r border-border"
            classList={{ "bg-background": path === props.at }}
          >
            <button
              type="button"
              title={path}
              aria-current={path === props.at ? "true" : undefined}
              class="flex min-h-control items-center gap-1.5 py-1 pl-3 text-sm -outline-offset-3"
              classList={{ "font-semibold text-heading": path === props.at }}
              onClick={() => props.onOpen(path)}
            >
              {name(path)}
              <Show when={props.files.get(path)?.mark}>
                <span class="size-2 rounded-full bg-primary">
                  <span class="sr-only">{t("themes.code.unsaved")}</span>
                </span>
              </Show>
            </button>
            <button
              type="button"
              aria-label={t("themes.code.closeFile", { path })}
              class="mx-1 grid size-7 place-items-center rounded-sm text-muted-foreground hover:bg-muted"
              onClick={() => props.onClose(path)}
            >
              <Icon name="close" size={14} />
            </button>
          </li>
        )}
      </For>
    </ul>
  );
}

export function Matches(props: { matches: readonly Found[]; onOpen: (match: Found) => void }) {
  return (
    <div class="p-2 text-sm">
      <p role="status" class="px-2 pb-1 text-muted-foreground">
        {props.matches.length
          ? `${t("themes.code.matches")}: ${props.matches.length}`
          : t("themes.code.noMatches")}
      </p>
      <ul>
        <For each={props.matches}>
          {(match) => (
            <li>
              <button
                type="button"
                class="flex w-full flex-col rounded-sm px-2 py-1.5 text-left hover:bg-muted"
                onClick={() => props.onOpen(match)}
              >
                <span class="text-xs text-muted-foreground wrap-anywhere">
                  {match.path}
                  {match.line ? `:${match.line}` : ""}
                </span>
                <Show when={match.text}>
                  <span class="w-full truncate font-mono text-xs text-heading">
                    {match.text.trim()}
                  </span>
                </Show>
              </button>
            </li>
          )}
        </For>
      </ul>
    </div>
  );
}

export function Problems(props: {
  checking: boolean;
  problems: readonly Problem[] | undefined;
  outdated: boolean;
  has: (path: string) => boolean;
  onOpen: (problem: Problem) => void;
}) {
  const where = (p: Problem) =>
    [p.file, p.line && t("themes.code.line", { line: p.line })].filter(Boolean).join(", ");
  return (
    <section
      aria-label={t("themes.code.problems")}
      class="max-h-56 shrink-0 overflow-y-auto border-t border-border text-sm empty:hidden"
      classList={{ hidden: !props.checking && !props.problems }}
    >
      <div role="status" class="px-4 py-2">
        <Show when={props.checking}>
          <span class="flex items-center gap-2">
            <Spinner size="sm" />
            {t("themes.code.checking")}
          </span>
        </Show>
        <Show when={props.problems}>
          {(problems) => (
            <span class="flex flex-wrap items-center gap-2 font-semibold text-heading">
              <Icon
                name={problems().length ? "error" : "check-circle"}
                class={problems().length ? "text-error-600" : "text-success-600"}
              />
              {problems().length
                ? `${t("themes.code.problems")}: ${problems().length}`
                : t("themes.code.noProblems")}
              <Show when={props.outdated}>
                <span class="font-normal text-muted-foreground">{t("themes.code.outdated")}</span>
              </Show>
            </span>
          )}
        </Show>
      </div>
      <ul class="pb-2 empty:hidden">
        <For each={props.problems}>
          {(p) => (
            <li>
              <Show
                when={p.file && props.has(p.file)}
                fallback={
                  <p class="px-4 py-1 wrap-anywhere whitespace-pre-wrap">
                    {[where(p), p.message].filter(Boolean).join(": ")}
                  </p>
                }
              >
                <button
                  type="button"
                  class="flex w-full flex-col px-4 py-1 text-left -outline-offset-3 hover:bg-muted"
                  onClick={() => props.onOpen(p)}
                >
                  <span class={`text-xs wrap-anywhere ${linkClass}`}>{where(p)}</span>
                  <span class="wrap-anywhere">{p.message}</span>
                </button>
              </Show>
            </li>
          )}
        </For>
      </ul>
    </section>
  );
}

export function MediaFile(props: { file: EditorFile; version: string }) {
  const type = () => pictureType(props.file.path);
  const content = createQuery(() => ({
    queryKey: tenantKey("theme-code-file", props.version, props.file.path),
    enabled: Boolean(type() && props.file.base64 === undefined),
    staleTime: Number.POSITIVE_INFINITY,
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/themes/revisions/{id}/code/file", {
          params: {
            header: tenantHeader(),
            path: { id: props.version },
            query: { path: props.file.path },
          },
        }),
      ),
  }));
  const base64 = () => props.file.base64 ?? content.data?.base64;
  return (
    <div class="absolute inset-0 grid place-items-center overflow-auto p-6">
      <Show
        when={type()}
        fallback={
          <p class="text-sm text-muted-foreground">
            {t("themes.code.binary", { size: kilobytes(props.file.size) })}
          </p>
        }
      >
        <Show when={base64()} fallback={<QueryState query={content}>{() => null}</QueryState>}>
          <figure class="flex flex-col items-center gap-2">
            <img
              src={`data:${type()};base64,${base64()}`}
              alt={t("themes.code.picture", { path: props.file.path })}
              class="max-h-80 max-w-full rounded-sm border border-border bg-subtle object-contain"
            />
            <figcaption class="text-sm text-muted-foreground">
              {kilobytes(props.file.size)}
            </figcaption>
          </figure>
        </Show>
      </Show>
    </div>
  );
}
