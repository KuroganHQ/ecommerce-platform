import {
  Alert,
  Button,
  buttonClass,
  EmptyState,
  ErrorState,
  Icon,
  LoadingState,
  linkClass,
  Menu,
  PermissionDenied,
  SearchBox,
  SelectField,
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
  Match,
  on,
  onCleanup,
  Show,
  Switch,
} from "solid-js";
import { DocsLink } from "../components/DocsLink.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { PlanLacks, PlanWay } from "../components/Plan.tsx";
import { CodeEditor, type Place } from "../components/theme/code/CodeEditor.tsx";
import {
  MeanwhileDialog,
  NewComponentDialog,
  PathDialog,
  SaveDialog,
} from "../components/theme/code/dialogs.tsx";
import { FileTree } from "../components/theme/code/FileTree.tsx";
import {
  ChangedFiles,
  Matches,
  MediaFile,
  OpenFiles,
  Problems,
} from "../components/theme/code/panels.tsx";
import { previewLink } from "../components/theme/Preview.tsx";
import { PreviewCard } from "../components/theme/PreviewCard.tsx";
import { PublishDialog } from "../components/theme/PublishDialog.tsx";
import { ChecksDialog, NewVersion } from "../components/theme/Versions.tsx";
import { errorMessage, plural, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { openDraftStore } from "../lib/code-draft.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useShopPlan } from "../lib/plan.ts";
import { useThemeAiRuns, useThemeVersions } from "../lib/queries.ts";
import { claims } from "../lib/session.ts";
import {
  type Change,
  type Changes,
  containsLive,
  currentFiles,
  type Draft,
  type EditorFile,
  moveDraft,
  NO_CHANGES,
  redraft,
  requestFiles,
  searchFiles,
  showsComponents,
  slug,
  withChange,
  withoutChange,
} from "../lib/theme-code.ts";
import { codeOpens } from "../lib/themes.ts";

type Version = Schemas["RevisionSummary"];
type Problem = Schemas["CodeProblem"];
type Saved = { version: Version; from: Draft };
type Checked = { version: string; changes: Changes };

const FIRST_FILE = "src/pages/index.astro";
const MAX_UPLOAD_BYTES = 2 * 1024 * 1024;
const PHONE = "(width < 48rem)";

const at = (id: string) => ({ params: { header: tenantHeader(), path: { id } } });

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
        description={
          <>
            {t("themes.code.description")} <DocsLink path="/themes/code-editor/" />
          </>
        }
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
  const plan = useShopPlan();
  const readOnly = () => phone() || plan.isPending || plan.data?.limits?.theme_code === false;
  const [params] = useSearchParams<{ version?: string }>();
  const versions = useThemeVersions();
  const runs = useThemeAiRuns();
  const items = () => versions.data?.items ?? [];
  const live = createMemo(() => items().find((v) => v.active));
  const numberOf = (id: string | undefined) => items().find((v) => v.id === id)?.number ?? 0;

  const [kept, setKept] = createSignal(true);
  const [draft, setDraft] = createSignal<Draft>();
  let store: Awaited<ReturnType<typeof openDraftStore>> | undefined;
  let left = false;
  onCleanup(() => {
    left = true;
  });
  const [restored] = createResource(async () => {
    try {
      store = await openDraftStore(props.draftKey, () => setKept(false));
      setDraft(await store.load());
    } catch {
      setKept(false);
    }
    return true;
  });
  const put = (next: Draft | undefined) => {
    setDraft(next);
    store?.keep(next);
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
  const changes = () => draft()?.changes ?? NO_CHANGES;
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
    const empty = {
      base: data.revision.id,
      state: data.state,
      changes: {},
      textBefore: {},
      changedOnBothSides: [],
    };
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
  const [reported, setReport] = createSignal<Checked & { problems: Problem[] }>();
  const report = () => (reported()?.version === base() ? reported() : undefined);
  const toCheck = (): Checked => ({ version: base() ?? "", changes: changes() });
  const refused = (e: unknown, sent: Checked) => {
    setError(e);
    if (e instanceof ApiError && e.code === "invalid_files")
      setReport({
        ...sent,
        problems: (e.detail ?? "").split("\n").map((message) => ({ message })),
      });
  };
  const check = createMutation(() => ({
    mutationFn: async (what: Checked) => ({
      ...what,
      ...(await unwrap(
        api.POST("/admin/v1/themes/revisions/{id}/code/check", {
          ...at(what.version),
          body: { files: requestFiles(what.changes) },
        }),
      )),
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
  const go = (id: string) => {
    if (!left) navigate(`/themes/code?version=${id}`, { replace: true });
  };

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
    return { version, from };
  };
  const save = createMutation(() => ({
    mutationFn: async (ask: { note: string; without?: Version }): Promise<Saved | undefined> => {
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
      return from && !from.changedOnBothSides.length ? send(from, ask.note) : undefined;
    },
    onMutate: () => setError(undefined),
    onSuccess: async (saved, ask) => {
      if (saved) {
        await refreshVersions();
        if (draft() === saved.from) {
          setDraft(undefined);
          store?.forget(saved.from);
          go(saved.version.id);
        }
        showToast({
          title: t("themes.queued", { number: saved.version.number }),
          closeLabel: t("common.close"),
        });
      }
      setDialog(undefined);
      if (ask.without) setMeanwhile(undefined);
    },
    onError: (e: unknown) => {
      setDialog(undefined);
      setMeanwhile(undefined);
      refused(e, toCheck());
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
  const both = () => draft()?.changedOnBothSides ?? [];
  const unsaved = () => (
    <p class="text-sm">
      <strong class="font-semibold text-heading">{plural("themes.code.count", changed())}</strong>{" "}
      {t(kept() ? "themes.code.kept" : "themes.code.notKept")}
    </p>
  );
  const askToSave = () => changed() && !readOnly() && setDialog("save");

  return (
    <div class="flex flex-col gap-4">
      <Show when={error()}>
        {(e) => (
          <ErrorState
            title={t("themes.actionFailed")}
            description={errorMessage(e())}
            action={<PlanWay error={e()} />}
          />
        )}
      </Show>
      <PlanLacks feature="theme_code" />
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
                if (d) put({ ...d, changedOnBothSides: [] });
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
            <Show when={!readOnly()}>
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
                header={showsComponents(files()) ? undefined : t("themes.code.noComponents")}
                items={[
                  {
                    label: t("themes.code.newComponent"),
                    disabled: !showsComponents(files()),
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
                <Button loading={check.isPending} onClick={() => check.mutate(toCheck())}>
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
                          disabled={readOnly()}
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
                    <OpenFiles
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
                      <Show when={!readOnly() && !f().locked}>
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
                        fallback={<MediaFile file={f()} version={base() ?? ""} />}
                      >
                        <CodeEditor
                          path={f().path}
                          text={f().text ?? ""}
                          readOnly={f().locked || readOnly()}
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
                checking={check.isPending && check.variables.version === base()}
                problems={report()?.problems}
                outdated={report() !== undefined && report()?.changes !== changes()}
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
