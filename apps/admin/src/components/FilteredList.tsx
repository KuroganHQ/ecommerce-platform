import {
  Button,
  Card,
  EmptyState,
  FilterBar,
  type FilterField,
  SearchBox,
  Tabs,
} from "@platform/ui";
import { useLocation, useNavigate, useSearchParams } from "@solidjs/router";
import { createInfiniteQuery } from "@tanstack/solid-query";
import { createMemo, createSignal, type JSX, mapArray, Show } from "solid-js";
import { plural, type TextKey, t } from "../i18n/index.ts";
import type { Change, Params } from "../lib/filter-params.ts";
import { createListExport } from "../lib/list-export.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { viewParams, viewQuery } from "../lib/saved-views.ts";
import { useSearchText } from "../lib/search-text.ts";
import { QueryState } from "./Page.tsx";
import { useSavedViews, ViewButton, ViewDialogs, type ViewTask } from "./SavedViews.tsx";

type Page = { items: unknown[]; next_cursor?: string | null };

export function createFilteredList<F extends object, P extends Page>(options: {
  name: string;
  read: (params: Params) => F;
  load: (filter: F, cursor: string | undefined) => Promise<P>;
  refetchOnMount?: "always";
}) {
  const [params, setParams] = useSearchParams();
  const filter = createMemo(() => options.read(params));
  const query = createInfiniteQuery(() => ({
    queryKey: tenantKey(options.name, filter()),
    queryFn: ({ pageParam }) => options.load(filter(), pageParam),
    refetchOnMount: options.refetchOnMount,
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last: P) => last.next_cursor ?? undefined,
  }));
  return {
    ...options,
    params,
    filter,
    query,
    change: setParams as Change<F>,
    openView: (view: string) => setParams({ view }),
    first: () => query.data?.pages[0],
    rows: () => (query.data?.pages.flatMap((page) => page.items) ?? []) as P["items"],
  };
}

type List<F extends object, P extends Page> = ReturnType<typeof createFilteredList<F, P>>;

export function FilteredList<F extends object, P extends Page>(props: {
  list: List<F, P>;
  search?: string;
  views?: readonly { value: string; label: TextKey; query: string; href?: string }[];
  fields: readonly FilterField[];
  total: number | null | undefined;
  count: (total: number) => string;
  summary?: JSX.Element;
  save: Parameters<typeof createListExport>[0];
  file: string;
  empty: JSX.Element;
  noMatch: { title: string; description?: string };
  cards?: boolean;
  children: JSX.Element;
}) {
  const { list } = props;
  const { can } = useMembership();
  const { text, setText } = useSearchText();
  const navigate = useNavigate();
  const location = useLocation();
  const savedList = list.name.replaceAll("-", "_");
  const views = useSavedViews(savedList);
  const [task, setTask] = createSignal<ViewTask>();
  const file = createListExport(props.save, props.file);
  const address = createMemo(() => viewQuery(list.filter()));
  const saved = createMemo(() =>
    views().find(
      (v) => v.id === list.params.view && viewQuery(list.read(viewParams(v.query))) === address(),
    ),
  );
  const fixed: NonNullable<typeof props.views> = props.views ?? [
    { value: "all", label: "lists.all", query: "" },
  ];
  const shown = createMemo(() => {
    const set = address().split("&");
    return fixed.find((v) => v.query && set.includes(v.query)) ?? fixed.find((v) => !v.query);
  });
  const narrowed = () => address() !== (shown()?.query ?? "");
  const show = (value: string) => {
    const view = views().find((v) => v.id === value);
    const own = fixed.find((v) => v.value === value);
    const query = view ? `view=${view.id}&${view.query}` : (own?.href ?? own?.query);
    navigate(query ? `${location.pathname}?${query}` : location.pathname);
  };
  const bar = () => (
    <div
      class="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 bg-subtle px-4 py-2.5 text-sm text-muted-foreground sm:px-5"
      classList={{ "border-b border-border": !props.cards, "rounded-lg": props.cards }}
    >
      <p role="status" class="min-w-0 flex-1 basis-56">
        {props.count(props.total ?? 0)}
        {props.summary}
      </p>
      <Show when={can("admin") && props.total}>
        {(total) => (
          <Button size="small" icon="export" loading={file.busy()} onClick={() => void file.save()}>
            {plural("lists.export", total())}
          </Button>
        )}
      </Show>
    </div>
  );
  const body = () => (
    <>
      <div class="mb-4 flex flex-wrap items-center gap-2">
        <Show when={props.search}>
          {(label) => (
            <SearchBox
              class="min-w-60 flex-1"
              label={label()}
              placeholder={label()}
              clearLabel={t("common.clearSearch")}
              value={text()}
              onChange={setText}
            />
          )}
        </Show>
        <FilterBar
          label={t("lists.filters")}
          addLabel={t("orders.filter.add")}
          doneLabel={t("orders.filter.done")}
          removeLabel={(name) => t("orders.filter.remove", { name })}
          fields={props.fields}
        />
        <ViewButton open={saved()} query={narrowed() ? address() : ""} onAsk={setTask} />
      </div>
      <QueryState query={list.query}>
        {() => (
          <Show
            when={list.rows().length}
            fallback={
              <Show when={narrowed() || "q" in list.filter()} fallback={props.empty}>
                <EmptyState
                  icon="search"
                  title={props.noMatch.title}
                  description={props.noMatch.description}
                  action={
                    <Button onClick={() => show(shown()?.value ?? "")}>{t("lists.clear")}</Button>
                  }
                />
              </Show>
            }
          >
            <Show
              when={!props.cards}
              fallback={
                <div class="grid gap-4">
                  <Card padding="none">{bar()}</Card>
                  {props.children}
                </div>
              }
            >
              <Card
                padding="none"
                footer={
                  list.query.hasNextPage ? (
                    <Button
                      loading={list.query.isFetchingNextPage}
                      onClick={() => void list.query.fetchNextPage()}
                    >
                      {t("common.loadMore")}
                    </Button>
                  ) : undefined
                }
              >
                {bar()}
                {props.children}
              </Card>
            </Show>
          </Show>
        )}
      </QueryState>
    </>
  );
  const fixedTabs = fixed.map(({ value, label }) => ({
    value,
    get label() {
      return t(label);
    },
  }));
  const tabs = mapArray(
    () => views().map((v) => v.id),
    (value) => ({
      value,
      get label() {
        return <span class="max-w-60 truncate">{views().find((v) => v.id === value)?.name}</span>;
      },
    }),
  );
  return (
    <>
      <Tabs
        label={t("lists.views")}
        value={saved()?.id ?? shown()?.value}
        onChange={show}
        items={[...fixedTabs, ...tabs()]}
        panel={body}
      />
      <ViewDialogs
        list={savedList}
        task={task()}
        onSaved={list.openView}
        onClose={() => setTask(undefined)}
      />
    </>
  );
}
