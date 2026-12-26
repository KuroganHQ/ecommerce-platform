import {
  Alert,
  Button,
  Card,
  controlClass,
  Dialog,
  EmptyState,
  Icon,
  linkClass,
  SelectField,
  showToast,
} from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Index, Show } from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { SaveBar } from "../components/SaveBar.tsx";
import { plural, t } from "../i18n/index.ts";
import { presetRange } from "../lib/analytics.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { refusal } from "../lib/content-api.ts";
import { addWords, searchState, synonymProblem } from "../lib/content-form.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { useMarkets } from "../lib/queries.ts";

const MAX_GROUPS = 500;

export default function SearchSynonyms() {
  const qc = useQueryClient();
  const { can } = useMembership();
  const markets = useMarkets();
  const query = createQuery(() => ({
    queryKey: tenantKey("synonyms"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/search/synonyms", { params: { header: tenantHeader() } })),
  }));
  const range = presetRange(30);
  const report = createQuery(() => ({
    queryKey: tenantKey("analytics", range.from, range.to, ""),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/analytics/dashboard", {
          params: { header: tenantHeader(), query: range },
        }),
      ),
  }));
  const [drafts, setDrafts] = createSignal<Record<string, string[][]>>({});
  const [checked, setChecked] = createSignal(false);
  const [error, setError] = createSignal<string>();
  const [placing, setPlacing] = createSignal<string>();
  let list: HTMLOListElement | undefined;

  const key = () => JSON.stringify(tenantKey("synonyms"));
  const saved = () => query.data?.groups ?? [];
  const groups = () => drafts()[key()] ?? saved();
  const dirty = () => key() in drafts();
  const setGroups = (next: string[][]) => setDrafts({ [key()]: next });
  const setGroup = (i: number, words: string[]) =>
    setGroups(groups().map((g, n) => (n === i ? words : g)));
  const focusGroup = (i: number) =>
    queueMicrotask(() => list?.querySelector<HTMLElement>(`li[data-group="${i}"] input`)?.focus());
  const addGroup = (words: string[] = []) => {
    if (groups().length >= MAX_GROUPS) return setError(t("content.synonymTooMany"));
    setChecked(false);
    setGroups([...groups(), words]);
    focusGroup(groups().length - 1);
  };
  const place = (word: string, group: number | undefined) => {
    setPlacing(undefined);
    if (group === undefined) return addGroup([word]);
    setGroup(group, addWords(groups()[group] ?? [], word));
    focusGroup(group);
  };
  const searches = () => report.data?.zero_result_searches ?? [];

  const save = createMutation(() => ({
    mutationFn: async (sent: string[][]) => {
      const k = tenantKey("synonyms");
      const view = await unwrap(
        api.PUT("/admin/v1/search/synonyms", {
          params: { header: tenantHeader() },
          body: { groups: sent },
        }),
      );
      return { k, view, sent };
    },
    onSuccess: ({ k, view, sent }) => {
      qc.setQueryData<Schemas["SynonymsView"]>(k, view);
      if (drafts()[JSON.stringify(k)] === sent) {
        setDrafts({});
        setChecked(false);
      }
      setError(undefined);
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    },
    onError: (e: unknown) => setError(refusal(e)),
  }));
  const submit = () => {
    setChecked(true);
    if (!groups().some(synonymProblem)) save.mutate(groups());
  };

  const searchAction = (word: string) => (
    <Show
      when={searchState(word, groups(), saved()) === "new"}
      fallback={
        <span class="flex shrink-0 flex-col items-end gap-0.5 text-xs text-muted-foreground">
          <span class="flex items-start gap-1">
            <Icon name="check" size={12} class="mt-0.5 shrink-0" />
            {t(
              searchState(word, groups(), saved()) === "saved"
                ? "content.inSavedGroup"
                : "content.inUnsavedGroup",
            )}
          </span>
          <Show when={searchState(word, groups(), saved()) === "saved" && markets.data?.shop_url}>
            {(shop) => (
              <a
                href={`${shop()}/search?q=${encodeURIComponent(word)}`}
                target="_blank"
                rel="noreferrer"
                class={linkClass}
              >
                {t("content.trySearch")}
                <span class="sr-only">: {word}</span>
              </a>
            )}
          </Show>
        </span>
      }
    >
      <Show when={can("admin")}>
        <Button
          size="small"
          aria-label={`${t("content.notFoundAdd")}: ${word}`}
          onClick={() => (groups().length ? setPlacing(word) : addGroup([word]))}
        >
          {t("content.notFoundAdd")}
        </Button>
      </Show>
    </Show>
  );
  const addButton = (variant: "default" | "confirm" = "default") => (
    <Button variant={variant} onClick={() => addGroup()}>
      {t("content.synonymAddGroup")}
    </Button>
  );
  const groupList = () => (
    <Card
      padding="none"
      labelledBy="synonym-groups"
      title={t("content.synonymGroups")}
      description={can("admin") ? t("content.synonymTyping") : undefined}
      footer={can("admin") ? addButton() : undefined}
    >
      <ol ref={list} class="divide-y divide-border">
        <Index each={groups()}>
          {(words, i) => (
            <li data-group={i}>
              <WordGroup
                number={i + 1}
                words={words()}
                readOnly={!can("admin")}
                problem={checked() ? synonymProblem(words()) : undefined}
                onChange={(next) => setGroup(i, next)}
                onRemove={() => setGroups(groups().filter((_, n) => n !== i))}
              />
            </li>
          )}
        </Index>
      </ol>
    </Card>
  );
  return (
    <>
      <PageHeader title={t("content.search")} description={t("content.synonymHelp")} />
      <Show when={query.data} fallback={<QueryState query={query}>{() => null}</QueryState>}>
        <div class="grid items-start gap-4 @4xl:grid-cols-[minmax(0,1fr)_20rem]">
          <div class="flex min-w-0 flex-col gap-4">
            <Show when={!can("admin")}>
              <Alert tone="info">{t("content.readOnly")}</Alert>
            </Show>
            <Show when={error()}>
              <Alert tone="error">{error()}</Alert>
            </Show>
            <Show
              when={groups().length}
              fallback={
                <Card>
                  <EmptyState
                    icon="search"
                    title={t("content.synonymEmpty")}
                    description={t("content.synonymEmptyDesc")}
                    action={can("admin") ? addButton("confirm") : undefined}
                  />
                </Card>
              }
            >
              {groupList()}
            </Show>
            <Show when={dirty()}>
              <SaveBar>
                <Button variant="confirm" loading={save.isPending} onClick={submit}>
                  {t("common.save")}
                </Button>
                <Button
                  category="tertiary"
                  disabled={save.isPending}
                  onClick={() => {
                    setDrafts({});
                    setChecked(false);
                    setError(undefined);
                  }}
                >
                  {t("content.discardChanges")}
                </Button>
                <p class="text-sm text-muted-foreground">{t("content.synonymDelay")}</p>
              </SaveBar>
            </Show>
          </div>
          <Show when={report.data}>
            <Card
              padding="none"
              labelledBy="not-found"
              title={t("content.notFound")}
              description={searches().length ? t("content.notFoundDesc") : undefined}
            >
              <Show
                when={searches().length}
                fallback={<p class="p-4 text-sm">{t("content.notFoundNone")}</p>}
              >
                <ul class="divide-y divide-border">
                  <For each={searches()}>
                    {(s) => (
                      <li class="flex items-center gap-3 px-4 sm:px-5 py-2 text-sm">
                        <span class="min-w-0 flex-1">
                          <span class="font-semibold text-heading wrap-anywhere">{s.query}</span>
                          <span class="block text-xs text-muted-foreground">
                            {plural("content.timesSearched", s.count)}
                          </span>
                        </span>
                        {searchAction(s.query)}
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            </Card>
          </Show>
        </div>
      </Show>
      <Show when={placing()}>
        {(word) => (
          <PlaceWord
            word={word()}
            groups={groups()}
            onClose={() => setPlacing(undefined)}
            onDone={(group) => place(word(), group)}
          />
        )}
      </Show>
    </>
  );
}

function PlaceWord(props: {
  word: string;
  groups: readonly (readonly string[])[];
  onClose: () => void;
  onDone: (group: number | undefined) => void;
}) {
  const formId = createUniqueId();
  const [group, setGroup] = createSignal("");
  return (
    <Dialog
      open
      size="sm"
      onOpenChange={(open) => !open && props.onClose()}
      title={t("content.placeWord", { word: props.word })}
      closeLabel={t("common.close")}
      footer={
        <>
          <Button onClick={() => props.onClose()}>{t("common.cancel")}</Button>
          <Button type="submit" form={formId} variant="confirm">
            {t("common.add")}
          </Button>
        </>
      }
    >
      <form
        id={formId}
        onSubmit={(e) => {
          e.preventDefault();
          props.onDone(group() ? Number(group()) : undefined);
        }}
      >
        <SelectField
          label={t("content.placeWordWhere")}
          description={t("content.placeWordHint")}
          value={group()}
          onChange={setGroup}
          options={[
            { value: "", label: t("content.newGroup") },
            ...props.groups.map((words, i) => ({
              value: String(i),
              label: words.join(", ") || t("content.synonymGroup", { number: i + 1 }),
            })),
          ]}
        />
      </form>
    </Dialog>
  );
}

function WordGroup(props: {
  number: number;
  words: string[];
  readOnly: boolean;
  problem: ReturnType<typeof synonymProblem>;
  onChange: (words: string[]) => void;
  onRemove: () => void;
}) {
  const [typed, setTyped] = createSignal("");
  const errorId = createUniqueId();
  let field: HTMLInputElement | undefined;
  const commit = () => {
    if (typed().trim()) props.onChange(addWords(props.words, typed()));
    setTyped("");
  };
  return (
    <fieldset class="flex min-w-0 items-start gap-2 px-4 sm:px-5 py-3">
      <legend class="sr-only">{t("content.synonymGroup", { number: props.number })}</legend>
      <div class="flex min-w-0 flex-1 flex-col gap-1">
        <ul class="flex flex-wrap items-center gap-2">
          <For each={props.words}>
            {(word) => (
              <li class="inline-flex min-h-control-sm items-center gap-1 rounded-md bg-neutral-50 pl-2 text-sm text-heading wrap-anywhere">
                <span classList={{ "pr-2": props.readOnly }}>{word}</span>
                <Show when={!props.readOnly}>
                  <button
                    type="button"
                    aria-label={`${t("common.remove")}: ${word}`}
                    class="grid size-6 shrink-0 place-items-center rounded-md text-muted-foreground hover:bg-muted hover:text-heading"
                    onClick={() => props.onChange(props.words.filter((w) => w !== word))}
                  >
                    <Icon name="close" size={12} />
                  </button>
                </Show>
              </li>
            )}
          </For>
          <Show when={!props.readOnly}>
            <li class="flex min-w-48 flex-1 gap-2">
              <input
                ref={field}
                type="text"
                class={controlClass}
                aria-label={t("content.synonymAddWordTo", { number: props.number })}
                placeholder={t("content.synonymAddWord")}
                aria-invalid={props.problem ? true : undefined}
                aria-describedby={props.problem ? errorId : undefined}
                value={typed()}
                onInput={(e) => setTyped(e.currentTarget.value)}
                onKeyDown={(e) => {
                  if (e.key !== "Enter" && e.key !== ",") return;
                  e.preventDefault();
                  commit();
                }}
                onBlur={commit}
              />
              <Button
                aria-label={t("content.synonymAddWordTo", { number: props.number })}
                onClick={() => {
                  commit();
                  field?.focus();
                }}
              >
                {t("common.add")}
              </Button>
            </li>
          </Show>
        </ul>
        <Show when={props.problem}>
          {(problem) => (
            <p id={errorId} role="alert" class="text-sm text-error-700">
              {t(`content.synonymProblems.${problem()}`)}
            </p>
          )}
        </Show>
      </div>
      <Show when={!props.readOnly}>
        <Button
          category="tertiary"
          size="small"
          iconOnly
          icon="remove"
          class="mt-1"
          aria-label={t("content.synonymRemoveGroup", { number: props.number })}
          onClick={() => props.onRemove()}
        />
      </Show>
    </fieldset>
  );
}
