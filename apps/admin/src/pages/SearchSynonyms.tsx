import { Alert, Button, Card, controlClass, EmptyState, Icon, showToast } from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Index, Show } from "solid-js";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { plural, t } from "../i18n/index.ts";
import { presetRange } from "../lib/analytics.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { refusal } from "../lib/content-api.ts";
import { addWords, synonymProblem } from "../lib/content-form.ts";
import { tenantKey, useMembership } from "../lib/me.ts";

const MAX_GROUPS = 500;

export default function SearchSynonyms() {
  const qc = useQueryClient();
  const { can } = useMembership();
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
  let list: HTMLOListElement | undefined;

  const key = () => JSON.stringify(tenantKey("synonyms"));
  const groups = () => drafts()[key()] ?? query.data?.groups ?? [];
  const dirty = () => key() in drafts();
  const setGroups = (next: string[][]) => setDrafts({ [key()]: next });
  const setGroup = (i: number, words: string[]) =>
    setGroups(groups().map((g, n) => (n === i ? words : g)));
  const addGroup = (words: string[] = []) => {
    if (groups().length >= MAX_GROUPS) return setError(t("content.synonymTooMany"));
    setChecked(false);
    setGroups([...groups(), words]);
    queueMicrotask(() => list?.querySelector<HTMLElement>("li:last-child input")?.focus());
  };
  const missing = () =>
    (report.data?.zero_result_searches ?? []).filter(
      (s) => !groups().some((g) => g.some((w) => w.toLowerCase() === s.query.toLowerCase())),
    );

  const save = createMutation(() => ({
    mutationFn: async () => {
      const k = tenantKey("synonyms");
      const view = await unwrap(
        api.PUT("/admin/v1/search/synonyms", {
          params: { header: tenantHeader() },
          body: { groups: groups() },
        }),
      );
      return { k, view };
    },
    onSuccess: ({ k, view }) => {
      qc.setQueryData<Schemas["SynonymsView"]>(k, view);
      setDrafts({});
      setChecked(false);
      setError(undefined);
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    },
    onError: (e: unknown) => setError(refusal(e)),
  }));
  const submit = () => {
    setChecked(true);
    if (!groups().some(synonymProblem)) save.mutate();
  };

  const addButton = (variant: "default" | "confirm" = "default") => (
    <Button icon="plus" variant={variant} onClick={() => addGroup()}>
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
            <li>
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
              <div class="sticky bottom-0 z-10 flex flex-wrap items-center gap-2 border-t border-border bg-background py-3">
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
              </div>
            </Show>
          </div>
          <Show when={report.data}>
            <Card
              padding="none"
              labelledBy="not-found"
              title={t("content.notFound")}
              description={missing().length ? t("content.notFoundDesc") : undefined}
            >
              <Show
                when={missing().length}
                fallback={
                  <p class="flex items-start gap-2 p-4 text-sm">
                    <Icon name="check-circle" class="mt-0.5 shrink-0 text-success-600" />
                    {t("content.notFoundNone")}
                  </p>
                }
              >
                <ul class="divide-y divide-border">
                  <For each={missing()}>
                    {(s) => (
                      <li class="flex items-center gap-3 px-4 py-2 text-sm">
                        <span class="min-w-0 flex-1">
                          <span class="font-semibold text-heading wrap-anywhere">{s.query}</span>
                          <span class="block text-xs text-muted-foreground">
                            {plural("content.timesSearched", s.count)}
                          </span>
                        </span>
                        <Show when={can("admin")}>
                          <Button
                            size="small"
                            aria-label={`${t("content.notFoundAdd")}: ${s.query}`}
                            onClick={() => addGroup([s.query])}
                          >
                            {t("content.notFoundAdd")}
                          </Button>
                        </Show>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            </Card>
          </Show>
        </div>
      </Show>
    </>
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
  const commit = () => {
    if (typed().trim()) props.onChange(addWords(props.words, typed()));
    setTyped("");
  };
  return (
    <fieldset class="flex min-w-0 items-start gap-2 px-4 py-3">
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
            <li class="min-w-36 flex-1">
              <input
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
