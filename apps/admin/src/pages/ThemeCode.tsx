import {
  Alert,
  Button,
  buttonClass,
  Card,
  EmptyState,
  ErrorState,
  Icon,
  LoadingState,
  linkClass,
  Menu,
  PermissionDenied,
  SearchBox,
  SelectField,
  Spinner,
  showToast,
} from "@platform/ui";
import { useNavigate, useSearchParams } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import {
  createEffect,
  createMemo,
  createResource,
  createSignal,
  For,
  type JSX,
  Match,
  on,
  onCleanup,
  Show,
  Switch,
} from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { CodeEditor, type Place } from "../components/theme/code/CodeEditor.tsx";
import {
  MeanwhileDialog,
  NewComponentDialog,
  PathDialog,
  SaveDialog,
} from "../components/theme/code/dialogs.tsx";
import { FileTree } from "../components/theme/code/FileTree.tsx";
import { previewLink } from "../components/theme/Preview.tsx";
import { PreviewCard } from "../components/theme/PreviewCard.tsx";
import { PublishDialog } from "../components/theme/PublishDialog.tsx";
import { ChecksDialog, NewVersion } from "../components/theme/Versions.tsx";
import { errorMessage, plural, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { draftKeeper, storedDraft } from "../lib/code-draft.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useThemeAiRuns, useThemeVersions } from "../lib/queries.ts";
import { claims } from "../lib/session.ts";
import {
  type Change,
  type Changes,
  containsLive,
  currentFiles,
  type Draft,
  type EditorFile,
  type Match as Found,
  moveDraft,
  pictureType,
  redraft,
  requestFiles,
  searchFiles,
  slug,
  withChange,
  withoutChange,
} from "../lib/theme-code.ts";
import { codeOpens } from "../lib/themes.ts";

type Version = Schemas["RevisionSummary"];
type Problem = Schemas["CodeProblem"];

const FIRST_FILE = "src/pages/index.astro";
const MAX_UPLOAD_BYTES = 2 * 1024 * 1024;
const PHONE = "(width < 48rem)";

const at = (id: string) => ({ params: { header: tenantHeader(), path: { id } } });
const kilobytes = (size: number) => `${Math.max(1, Math.round(size / 1024))} kB`;

const readCode = (id: string) => unwrap(api.GET("/admin/v1/themes/revisions/{id}/code", at(id)));

function usePhone() {
  const query = window.matchMedia(PHONE);
  const [phone, setPhone] = createSignal(query.matches);
  const listen = () => setPhone(query.matches);
  query.addEventListener("change", listen);
  onCleanup(() => query.removeEventListener("change", listen));
  return phone;
}

const readBase64 = (file: File) =>
  new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result).split(",")[1] ?? "");
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(file);
  });

export default function ThemeCode() {
  const { can, current } = useMembership();
  return (
    <>
      <PageHeader
        title={t("themes.code.title")}
        description={t("themes.code.description")}
        back={{ href: "/themes", label: t("themes.title") }}
      />
      <Show
        when={current()?.tenant_id}
        keyed
        fallback={<LoadingState label={t("common.loading")} />}
      >
        {(shop) => (
          <Show
            when={can("admin")}
            fallback={
              <PermissionDenied
                title={t("common.forbiddenTitle")}
                description={t("common.forbiddenDesc")}
              />
            }
          >
            <Editor draftKey={`${claims()?.sub}:${shop}`} />
          </Show>
        )}
      </Show>
    </>
  );
}

function Editor(props: { draftKey: string }) {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const phone = usePhone();
  const [params] = useSearchParams<{ version?: string }>();
  const versions = useThemeVersions();
  const runs = useThemeAiRuns();
  const items = () => versions.data?.items ?? [];
  const live = createMemo(() => items().find((v) => v.active));
  const numberOf = (id: string | undefined) => items().find((v) => v.id === id)?.number ?? 0;

  const [kept, setKept] = createSignal(true);
  const [draft, setDraft] = createSignal<Draft>();
  const [restored] = createResource(async () => {
    const stored = await storedDraft(props.draftKey).catch(() => void setKept(false));
    setDraft(stored);
    return true;
  });
  const keep = draftKeeper(props.draftKey, () => setKept(false));
  const put = (next: Draft | undefined) => {
    setDraft(next);
    void keep(next);
  };
  const wanted = () => params.version;
  const base = createMemo(() =>
    restored() ? (draft()?.base ?? wanted() ?? live()?.id) : undefined,
  );
  const elsewhere = () => Boolean(draft() && wanted() && wanted() !== draft()?.base);

  const codeKey = (id: string | undefined, liveId = live()?.id) =>
    tenantKey("theme-code", id, liveId);
  const code = createQuery(() => ({
    queryKey: codeKey(base()),
    enabled: Boolean(base() && live()),
    queryFn: () => readCode(base() ?? ""),
    staleTime: Number.POSITIVE_INFINITY,
    placeholderData: (before: Schemas["ThemeCode"] | undefined) =>
      before?.revision.id === base() ? before : undefined,
  }));
  const saved = () => code.data?.items ?? [];
  const changes = (): Changes => draft()?.changes ?? {};
  const files = createMemo(() => currentFiles(saved(), changes()));
  const byPath = createMemo(() => new Map(files().map((f) => [f.path, f])));
  const deleted = () => Object.keys(changes()).filter((path) => changes()[path] === null);
  const changed = () => Object.keys(changes()).length;

  const [tabs, setTabs] = createSignal<readonly string[]>([]);
  const [chosen, setChosen] = createSignal<string>();
  const openTabs = createMemo(() => tabs().filter((path) => byPath().has(path)));
  const file = createMemo(() => {
    const path = chosen();
    return (path && byPath().get(path)) || byPath().get(openTabs().at(-1) ?? "");
  });
  const path = createMemo(() => file()?.path);
  const [place, setPlace] = createSignal<Place>();
  const open = (to: string, line = 0, column = 1) => {
    if (!byPath().has(to)) return;
    setTabs((all) => (all.includes(to) ? all : [...all, to]));
    setChosen(to);
    if (line) setPlace({ path: to, line, column });
  };
  const close = (gone: string) => {
    const left = openTabs().filter((p) => p !== gone);
    if (gone === path()) setChosen(left[Math.max(0, openTabs().indexOf(gone) - 1)]);
    setTabs(left);
  };
  createEffect(
    on(
      () => code.data?.revision.id,
      (id) => {
        if (!id || openTabs().length) return;
        for (const p of Object.keys(changes())) open(p);
        if (!openTabs().length) open(FIRST_FILE);
      },
    ),
  );

  const change = (work: (now: Changes) => Changes) => {
    const data = code.data;
    if (!data) return;
    const empty = { base: data.revision.id, state: data.state, changes: {}, was: {}, both: [] };
    const now = draft() ?? empty;
    put(redraft(data.items, now, work(now.changes)));
  };
  const write = (to: string, content: Change) =>
    change((now) => withChange(saved(), now, to, content));
  const rename = (from: EditorFile, to: string) => {
    if (from.text === null) return;
    const text = from.text;
    change((now) => withChange(saved(), withChange(saved(), now, to, { text }), from.path, null));
    setTabs((all) => all.map((p) => (p === from.path ? to : p)));
    setChosen(to);
  };

  const [error, setError] = createSignal<unknown>();
  const [report, setReport] = createSignal<{ problems: Problem[]; of: Changes }>();
  const refused = (e: unknown) => {
    setError(e);
    if (e instanceof ApiError && e.code === "invalid_files")
      setReport({
        problems: (e.detail ?? "").split("\n").map((message) => ({ message })),
        of: changes(),
      });
  };
  const check = createMutation(() => ({
    mutationFn: async (of: Changes) => ({
      ...(await unwrap(
        api.POST("/admin/v1/themes/revisions/{id}/code/check", {
          ...at(base() ?? ""),
          body: { files: requestFiles(of) },
        }),
      )),
      of,
    }),
    onMutate: () => {
      setError(undefined);
      setReport(undefined);
    },
    onSuccess: setReport,
    onError: refused,
  }));

  const [dialog, setDialog] = createSignal<"component" | "file" | "rename" | "save">();
  const [meanwhile, setMeanwhile] = createSignal<{ live: Version; note: string }>();
  const go = (id: string) => navigate(`/themes/code?version=${id}`, { replace: true });

  /** Reads version `id` as it is now and takes the unsaved changes over to it. */
  const moveTo = async (id: string, liveId: string): Promise<Draft | undefined> => {
    const fresh = await readCode(id);
    const mine = draft();
    qc.setQueryData(codeKey(id, liveId), fresh);
    const moved = mine && moveDraft(mine, fresh);
    put(moved);
    go(id);
    return moved;
  };
  const refreshVersions = () => qc.invalidateQueries({ queryKey: tenantKey("theme-revisions") });
  const sent = submission();
  const send = async (from: Draft, note: string) => {
    const body = { files: requestFiles(from.changes), state: from.state, ...(note && { note }) };
    const version = await unwrap(
      api.POST("/admin/v1/themes/revisions/{id}/code", {
        params: { header: sent.header(body), path: { id: from.base } },
        body,
      }),
    );
    sent.done();
    return version;
  };
  const save = createMutation(() => ({
    mutationFn: async (ask: { note: string; without?: Version }): Promise<Version | undefined> => {
      let from = draft();
      if (!from) return undefined;
      if (!ask.without)
        try {
          return await send(from, ask.note);
        } catch (e) {
          if (!(e instanceof ApiError && e.code === "theme_changed")) throw e;
        }
      await refreshVersions();
      const now = live();
      if (!now) return undefined;
      if (ask.without?.id !== now.id && !containsLive(items(), now.id, from.base)) {
        setMeanwhile({ live: now, note: ask.note });
        return undefined;
      }
      from = await moveTo(from.base, now.id);
      return from && !from.both.length ? send(from, ask.note) : undefined;
    },
    onMutate: () => setError(undefined),
    onSuccess: async (version, ask) => {
      setDialog(undefined);
      if (ask.without) setMeanwhile(undefined);
      if (!version) return;
      await refreshVersions();
      put(undefined);
      setReport(undefined);
      go(version.id);
      showToast({
        title: t("themes.queued", { number: version.number }),
        closeLabel: t("common.close"),
      });
    },
    onError: (e: unknown) => {
      setDialog(undefined);
      setMeanwhile(undefined);
      refused(e);
    },
  }));
  const move = createMutation(() => ({
    mutationFn: (to: Version) => moveTo(to.id, to.id),
    onSuccess: () => setMeanwhile(undefined),
    onError: (e: unknown) => {
      setMeanwhile(undefined);
      setError(e);
    },
  }));

  let uploads!: HTMLInputElement;
  const upload = async (chosenFiles: readonly File[]) => {
    for (const f of chosenFiles) {
      if (f.size > MAX_UPLOAD_BYTES) {
        showToast({
          title: `${f.name}: ${t("themes.code.tooBig")}`,
          tone: "error",
          closeLabel: t("common.close"),
        });
        continue;
      }
      const to = `public/${slug(f.name)}`;
      write(to, { base64: await readBase64(f) });
      open(to);
    }
  };

  const [query, setQuery] = createSignal("");
  const matches = createMemo(() => searchFiles(files(), query()));

  const version = () => items().find((v) => v.id === base());
  const made = () => {
    const v = version();
    return v?.change === "code" && !v.published_at ? v : undefined;
  };
  const [publishing, setPublishing] = createSignal<Version>();
  const [checksOf, setChecksOf] = createSignal<string>();
  const [preview, setPreview] = createSignal<{ id: string; number: number; url: string }>();
  const openPreview = createMutation(() => ({
    mutationFn: async (v: Version) => ({
      id: v.id,
      number: v.number,
      url: (await previewLink(v.id)).url,
    }),
    onSuccess: setPreview,
    onError: setError,
  }));

  const names = () =>
    items()
      .filter((v) => codeOpens(v, runs.data?.items ?? []))
      .map((v) => ({
        value: v.id,
        label: [
          t("themes.version", { number: v.number }),
          v.active ? t("themes.code.live") : t(`themes.changes.${v.change as "fork"}`),
          v.note,
        ]
          .filter(Boolean)
          .join(" · "),
      }));
  const both = () => draft()?.both ?? [];
  const unsaved = () => (
    <p class="text-sm">
      <strong class="font-semibold text-heading">{plural("themes.code.count", changed())}</strong>{" "}
      {t(kept() ? "themes.code.kept" : "themes.code.notKept")}
    </p>
  );
  const askToSave = () => changed() && !phone() && setDialog("save");

  return (
    <div class="flex flex-col gap-4">
      <Show when={error()}>
        {(e) => <ErrorState title={t("themes.actionFailed")} description={errorMessage(e())} />}
      </Show>
      <Show when={phone()}>
        <Alert tone="info">{t("themes.code.phone")}</Alert>
      </Show>
      <Switch>
        <Match when={versions.isSuccess && !live()}>
          <EmptyState
            icon="template"
            title={t("themes.empty")}
            description={t("themes.emptyHint")}
          />
        </Match>
        <Match when={elsewhere() && draft()}>
          {(mine) => (
            <Alert
              tone="warning"
              title={t("themes.code.other", { base: numberOf(mine().base) })}
              actions={
                <>
                  <Button variant="confirm" onClick={() => go(mine().base)}>
                    {t("themes.code.goOn")}
                  </Button>
                  <Button onClick={() => put(undefined)}>{t("themes.code.discard")}</Button>
                </>
              }
            >
              {t("themes.code.otherDesc", { wanted: numberOf(wanted()) })}
            </Alert>
          )}
        </Match>
        <Match when={!code.data}>
          <Show
            when={versions.isError}
            fallback={<QueryState query={code}>{() => null}</QueryState>}
          >
            <QueryState query={versions}>{() => null}</QueryState>
          </Show>
        </Match>
        <Match when={code.data}>
          <Show when={made()}>
            {(v) => (
              <NewVersion
                version={v()}
                canPublish
                loadingPreview={openPreview.isPending}
                onPreview={openPreview.mutate}
                onPublish={setPublishing}
                onChecks={(of) => setChecksOf(of.id)}
              />
            )}
          </Show>
          <Show when={preview()?.id === base() && preview()}>
            {(p) => (
              <PreviewCard
                preview={p()}
                publish={undefined}
                onClose={() => setPreview(undefined)}
              />
            )}
          </Show>
          <Show when={!containsLive(items(), live()?.id, base() ?? "")}>
            <Alert tone="info">
              {t("themes.code.behind", {
                base: numberOf(base()),
                live: live()?.number ?? 0,
              })}
            </Alert>
          </Show>
          <Show when={both().length}>
            <Alert
              tone="warning"
              live
              onDismiss={() => {
                const d = draft();
                if (d) put({ ...d, both: [] });
              }}
              dismissLabel={t("common.close")}
            >
              <p>{t("themes.code.both", { base: numberOf(base()) })}</p>
              <ul class="mt-1 list-disc pl-5">
                <For each={both()}>
                  {(p) => (
                    <li>
                      <button
                        type="button"
                        class={`font-mono ${linkClass}`}
                        onClick={() => open(p)}
                      >
                        {p}
                      </button>
                    </li>
                  )}
                </For>
              </ul>
            </Alert>
          </Show>

          <div class="flex flex-wrap items-end gap-3">
            <SelectField
              class="w-full sm:w-80"
              label={t("themes.code.startFrom")}
              value={base() ?? ""}
              options={names()}
              onChange={go}
            />
            <Show when={!phone()}>
              <Menu
                triggerLabel={t("themes.code.new")}
                triggerClass={buttonClass()}
                trigger={
                  <>
                    <Icon name="plus" />
                    {t("themes.code.new")}
                    <Icon name="chevron-down" />
                  </>
                }
                items={[
                  {
                    label: t("themes.code.newComponent"),
                    onSelect: () => setDialog("component"),
                  },
                  { label: t("themes.code.newFile"), onSelect: () => setDialog("file") },
                  {
                    label: t("themes.code.upload"),
                    icon: "upload",
                    onSelect: () => uploads.click(),
                  },
                ]}
              />
              <input
                ref={uploads}
                type="file"
                multiple
                accept="image/*,.woff,.woff2"
                class="sr-only"
                aria-label={t("themes.code.upload")}
                tabIndex={-1}
                onChange={(e) => {
                  void upload([...(e.currentTarget.files ?? [])]);
                  e.currentTarget.value = "";
                }}
              />
              <Show when={changed()}>
                <div class="min-w-0 flex-1 basis-64">{unsaved()}</div>
              </Show>
              <div class="ml-auto flex flex-wrap gap-2">
                <Button loading={check.isPending} onClick={() => check.mutate(changes())}>
                  {t("themes.code.check")}
                </Button>
                <Button variant="confirm" disabled={!changed()} onClick={askToSave}>
                  {t("themes.code.save")}
                </Button>
              </div>
            </Show>
          </div>
          <div class="grid gap-4 @4xl:h-[calc(100dvh-20.75rem)] @4xl:min-h-[30rem] @4xl:grid-cols-[18rem_minmax(0,1fr)]">
            <section
              aria-label={t("themes.code.files")}
              class="flex min-h-0 flex-col rounded-lg border border-border bg-background"
            >
              <div class="border-b border-border p-2">
                <SearchBox
                  label={t("themes.code.search")}
                  placeholder={t("themes.code.search")}
                  clearLabel={t("themes.code.clearSearch")}
                  value={query()}
                  onChange={setQuery}
                />
              </div>
              <div class="min-h-0 flex-1 overflow-y-auto @max-4xl:max-h-72">
                <Show
                  when={query()}
                  fallback={<FileTree files={files()} current={path()} onOpen={open} />}
                >
                  <Matches matches={matches()} onOpen={(m) => open(m.path, m.line, m.column)} />
                </Show>
              </div>
              <Show when={deleted().length}>
                <ul class="max-h-40 overflow-y-auto border-t border-border px-3 py-2 text-sm">
                  <For each={deleted()}>
                    {(p) => (
                      <li class="flex items-center justify-between gap-2">
                        <span class="min-w-0 wrap-anywhere">
                          {t("themes.code.removed", { path: p })}
                        </span>
                        <Button
                          size="small"
                          category="tertiary"
                          aria-label={`${t("themes.code.restore")}: ${p}`}
                          onClick={() => change((now) => withoutChange(now, p))}
                        >
                          {t("themes.code.restore")}
                        </Button>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            </section>

            <section
              aria-label={t("themes.code.file")}
              class="flex min-h-0 min-w-0 flex-col overflow-hidden rounded-lg border border-border bg-background"
            >
              <Show
                when={file()}
                fallback={
                  <p class="m-auto p-8 text-sm text-muted-foreground">
                    {t(phone() ? "themes.code.chooseShort" : "themes.code.choose")}
                  </p>
                }
              >
                {(f) => (
                  <>
                    <Tabs
                      open={openTabs()}
                      files={byPath()}
                      at={f().path}
                      onOpen={open}
                      onClose={close}
                    />
                    <div class="flex items-center gap-2 border-b border-border py-1 pr-2 pl-4 text-sm">
                      <h2 class="min-w-0 truncate font-mono text-xs text-muted-foreground">
                        {f().path}
                      </h2>
                      <Show when={!phone() && !f().locked}>
                        <span class="ml-auto">
                          <Menu
                            triggerLabel={t("themes.code.fileActions")}
                            triggerClass={buttonClass({
                              category: "tertiary",
                              size: "small",
                              iconOnly: true,
                            })}
                            trigger={<Icon name="ellipsis_v" />}
                            items={[
                              ...(f().text !== null
                                ? [
                                    {
                                      label: t("themes.code.rename"),
                                      icon: "pencil" as const,
                                      onSelect: () => setDialog("rename"),
                                    },
                                  ]
                                : []),
                              ...(f().mark === "changed"
                                ? [
                                    {
                                      label: t("themes.code.revert"),
                                      icon: "undo" as const,
                                      onSelect: () => change((now) => withoutChange(now, f().path)),
                                    },
                                  ]
                                : []),
                              {
                                label: t("themes.code.remove"),
                                icon: "remove" as const,
                                danger: true,
                                onSelect: () => write(f().path, null),
                              },
                            ]}
                          />
                        </span>
                      </Show>
                    </div>
                    <Show when={f().locked || f().unused}>
                      <p class="flex items-center gap-2 border-b border-border bg-subtle px-4 py-2 text-sm">
                        <Icon name={f().locked ? "lock" : "information-o"} size={16} />
                        {t(f().locked ? "themes.code.lockedFile" : "themes.code.unusedFile")}
                      </p>
                    </Show>
                    <div class="relative min-h-[24rem] flex-1 @4xl:min-h-0">
                      <Show
                        when={f().text !== null}
                        fallback={<Binary file={f()} version={base() ?? ""} />}
                      >
                        <CodeEditor
                          path={f().path}
                          text={f().text ?? ""}
                          readOnly={f().locked || phone()}
                          wrap={phone()}
                          problems={report()?.problems ?? []}
                          place={place()}
                          describedBy="code-leave"
                          onChange={(text) => write(f().path, { text })}
                          onSearch={() =>
                            document
                              .querySelector<HTMLElement>('main input[type="search"]')
                              ?.focus()
                          }
                          onSave={askToSave}
                        />
                      </Show>
                    </div>
                    <p
                      id="code-leave"
                      class="border-t border-border px-4 py-1.5 text-xs text-muted-foreground"
                      classList={{ "sr-only": phone() }}
                    >
                      {t("themes.code.leave")}
                    </p>
                  </>
                )}
              </Show>
              <Problems
                checking={check.isPending}
                problems={report()?.problems}
                outdated={report() !== undefined && report()?.of !== changes()}
                has={(p) => byPath().has(p)}
                onOpen={(p) => p.file && open(p.file, p.line ?? 1, p.column ?? 1)}
              />
            </section>
          </div>
        </Match>
      </Switch>

      <Show when={dialog() === "component"}>
        <NewComponentDialog
          taken={(p) => byPath().has(p)}
          onCreate={(added, first) => {
            change((now) => ({ ...now, ...added }));
            for (const p of Object.keys(added)) open(p);
            open(first);
            setDialog(undefined);
          }}
          onClose={() => setDialog(undefined)}
        />
      </Show>
      <Show when={dialog() === "file"}>
        <PathDialog
          title={t("themes.code.newFile")}
          confirm={t("themes.code.create")}
          start="src/components/"
          taken={(p) => byPath().has(p)}
          onPath={(p) => {
            write(p, { text: "" });
            open(p);
            setDialog(undefined);
          }}
          onClose={() => setDialog(undefined)}
        />
      </Show>
      <Show when={dialog() === "rename" && file()} keyed>
        {(f) => (
          <PathDialog
            title={t("themes.code.rename")}
            confirm={t("themes.code.rename")}
            start={f.path}
            taken={(p) => byPath().has(p)}
            onPath={(p) => {
              rename(f, p);
              setDialog(undefined);
            }}
            onClose={() => setDialog(undefined)}
          />
        )}
      </Show>
      <Show when={dialog() === "save"}>
        <SaveDialog
          summary={<ChangedFiles changes={changes()} />}
          pending={save.isPending}
          onSave={(note) => save.mutate({ note })}
          onClose={() => setDialog(undefined)}
        />
      </Show>
      <Show when={meanwhile()}>
        {(m) => (
          <MeanwhileDialog
            base={numberOf(base())}
            live={m().live.number}
            pending={save.isPending || move.isPending}
            onMove={() => move.mutate(m().live)}
            onKeep={() => save.mutate({ note: m().note, without: m().live })}
            onClose={() => setMeanwhile(undefined)}
          />
        )}
      </Show>
      <ChecksDialog
        version={items().find((v) => v.id === checksOf())}
        waiting={made()}
        onClose={() => setChecksOf(undefined)}
      />
      <PublishDialog
        version={publishing()}
        live={live()}
        onClose={() => setPublishing(undefined)}
        onPublished={() => setPreview(undefined)}
        onFailed={setError}
      />
    </div>
  );
}

function ChangedFiles(props: { changes: Changes }): JSX.Element {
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

function Tabs(props: {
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

function Matches(props: { matches: readonly Found[]; onOpen: (match: Found) => void }) {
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

function Problems(props: {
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

function Binary(props: { file: EditorFile; version: string }) {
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
