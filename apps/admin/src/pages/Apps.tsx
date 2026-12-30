import { Badge, Card, EmptyState, SearchBox, SelectField } from "@platform/ui";
import { A } from "@solidjs/router";
import { createSignal, For, Show } from "solid-js";
import { AppIcon } from "../components/AppIcon.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { t } from "../i18n/index.ts";
import {
  CATEGORIES,
  type CatalogEntry,
  catalogEntries,
  findEntries,
  useCatalog,
} from "../lib/apps.ts";
import { useMembership } from "../lib/me.ts";
import { useModules } from "../lib/modules.ts";
import { canOpen } from "../lib/nav.ts";

const Entry = (props: { entry: CatalogEntry }) => (
  <li class="relative flex gap-3 rounded-md p-3 hover:bg-subtle">
    <AppIcon picture={props.entry.picture} category={props.entry.category} />
    <div class="flex min-w-0 flex-col items-start gap-1">
      <A
        href={props.entry.href}
        class="font-semibold wrap-anywhere text-heading after:absolute after:inset-0 after:rounded-md hover:underline"
      >
        {props.entry.name}
      </A>
      <p class="line-clamp-2 text-sm">{props.entry.about}</p>
      <p class="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
        <For each={props.entry.badges}>
          {(badge) => <Badge tone={badge.tone}>{badge.label}</Badge>}
        </For>
        {t(props.entry.builtIn ? "apps.builtInApp" : "apps.thirdParty")}
      </p>
    </div>
  </li>
);

const Section = (props: { id: string; title: string; entries: CatalogEntry[] }) => (
  <Show when={props.entries.length > 0}>
    <Card padding="none" labelledBy={props.id} title={props.title} count={props.entries.length}>
      <ul
        aria-labelledby={props.id}
        class="grid gap-1 px-1 pb-2 sm:px-2 @2xl:grid-cols-2 @5xl:grid-cols-3"
      >
        <For each={props.entries}>{(entry) => <Entry entry={entry} />}</For>
      </ul>
    </Card>
  </Show>
);

export default function Apps() {
  const { access } = useMembership();
  const catalog = useCatalog();
  const modules = useModules();
  const [query, setQuery] = createSignal("");
  const [category, setCategory] = createSignal("");
  const both = {
    get data() {
      return (
        catalog.data &&
        modules.data &&
        catalogEntries(catalog.data, modules.data.items, (path) => canOpen(path, access()))
      );
    },
    get isPending() {
      return catalog.isPending || modules.isPending;
    },
    get isError() {
      return catalog.isError || modules.isError;
    },
    get error() {
      return catalog.error ?? modules.error;
    },
    refetch: () => Promise.all([catalog.refetch(), modules.refetch()]),
  };

  return (
    <>
      <PageHeader title={t("nav.apps")} description={t("apps.lead")} />
      <QueryState query={both}>
        {(entries) => {
          const found = () => findEntries(entries, query(), category());
          return (
            <div class="flex flex-col gap-4">
              <div class="flex flex-col gap-2 sm:flex-row">
                <SearchBox
                  class="min-w-0 flex-1"
                  label={t("apps.search")}
                  placeholder={t("apps.search")}
                  clearLabel={t("common.clearSearch")}
                  value={query()}
                  onChange={setQuery}
                />
                <SelectField
                  class="sm:w-64"
                  hideLabel
                  label={t("apps.category")}
                  value={category()}
                  options={[
                    { value: "", label: t("apps.allCategories") },
                    ...CATEGORIES.map((c) => ({ value: c, label: t(`apps.categories.${c}`) })),
                  ]}
                  onChange={setCategory}
                />
              </div>
              <Section
                id="apps-installed"
                title={t("apps.inUse")}
                entries={found().filter((e) => e.installed)}
              />
              <Section
                id="apps-more"
                title={t("apps.toAdd")}
                entries={found().filter((e) => !e.installed)}
              />
              <Show when={found().length === 0}>
                <EmptyState
                  icon="apps"
                  title={t("apps.noMatches")}
                  description={t("apps.noMatchesDesc")}
                />
              </Show>
            </div>
          );
        }}
      </QueryState>
    </>
  );
}
