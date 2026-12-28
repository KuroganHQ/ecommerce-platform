import { Button, Dialog, Icon, Spinner } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import {
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  For,
  on,
  onCleanup,
  Show,
} from "solid-js";
import { productName, type TextKey, t } from "../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../lib/api.ts";
import { ask } from "../lib/assistant.ts";
import { tenantKey, useMembership } from "../lib/me.ts";
import { findPages } from "../lib/nav.ts";

const LIMIT = 5;
const MIN_RECORD_QUERY = 2;
const ASK = "ask";

interface Hit {
  href: string;
  label: string;
  detail?: string | null;
}

const isMac = /Mac|iPhone|iPad/.test(navigator.platform);

export function SearchButton(props: { ref: (el: HTMLButtonElement) => void; onClick: () => void }) {
  return (
    <button
      ref={props.ref}
      type="button"
      aria-keyshortcuts="Control+K Meta+K"
      class="flex h-control w-full items-center gap-2.5 rounded-md border border-border-strong bg-background px-3 text-sm text-muted-foreground hover:border-input"
      onClick={() => props.onClick()}
    >
      <Icon name="search" />
      <span class="truncate">{t("search.open")}</span>
      <span
        aria-hidden="true"
        class="ml-auto rounded-sm bg-neutral-50 px-1.5 py-0.5 text-xs whitespace-nowrap @max-2xl:hidden"
      >
        {isMac ? "⌘ K" : "Ctrl K"}
      </span>
    </button>
  );
}

function SearchPanel(props: { onClose: () => void; onPick: () => void }) {
  const { access } = useMembership();
  const listId = createUniqueId();
  const [text, setText] = createSignal("");
  const [settled, setSettled] = createSignal("");
  const [picked, setPicked] = createSignal<string>();
  const query = () => text().trim();

  createEffect(
    on(query, (q) => {
      setPicked(undefined);
      const timer = setTimeout(() => setSettled(q), 200);
      onCleanup(() => clearTimeout(timer));
    }),
  );

  const records = <T,>(
    label: TextKey,
    load: (q: string, signal: AbortSignal) => Promise<{ items: T[] }>,
    hit: (item: T) => Hit,
  ) => {
    const result = createQuery(() => {
      const q = settled();
      return {
        queryKey: tenantKey("search", label, q),
        queryFn: ({ signal }: { signal: AbortSignal }) => load(q, signal),
        enabled: q.length >= MIN_RECORD_QUERY,
        retry: false,
        gcTime: 0,
      };
    });
    return {
      label,
      hits: () => (query() === settled() && result.isSuccess ? result.data.items.map(hit) : []),
      failed: () => query() === settled() && result.isError,
      loading: () =>
        query().length >= MIN_RECORD_QUERY && (query() !== settled() || result.isFetching),
    };
  };
  const params = (q: string) => ({ header: tenantHeader(), query: { q, limit: LIMIT } });

  const sources = [
    records(
      "orders.title",
      (q, signal) => unwrap(api.GET("/admin/v1/orders", { params: params(q), signal })),
      (o) => ({ href: `/orders/${o.id}`, label: o.number, detail: o.email }),
    ),
    records(
      "nav.products",
      (q, signal) => unwrap(api.GET("/admin/v1/products", { params: params(q), signal })),
      (p) => ({ href: `/products/${p.id}`, label: productName(p.name), detail: p.default_sku }),
    ),
    records(
      "customers.title",
      (q, signal) => unwrap(api.GET("/admin/v1/customers", { params: params(q), signal })),
      (c) => ({
        href: `/customers/${c.id}`,
        label: c.name ?? c.email,
        detail: c.name ? c.email : undefined,
      }),
    ),
  ];

  const pages = (): Hit[] =>
    findPages(query(), access())
      .slice(0, LIMIT)
      .map(({ page, section }) => ({
        href: page.href,
        label: t(page.label),
        detail: section && section.label !== page.label ? t(section.label) : undefined,
      }));
  const groups = createMemo(() => {
    const all: { label: TextKey; hits: Hit[] }[] = [
      { label: "search.pages", hits: pages() },
      ...sources.map((s) => ({ label: s.label, hits: s.hits() })),
    ];
    return all.filter((g) => g.hits.length > 0);
  });
  const hits = () => groups().flatMap((g) => g.hits);
  const options = () => [...hits().map((h) => h.href), ...(query() ? [ASK] : [])];
  const active = () => options().find((key) => key === picked()) ?? hits()[0]?.href;
  const optionId = (key: string | undefined) => key && `${listId}-${key}`;
  const loading = () => sources.some((s) => s.loading());
  const failed = () => sources.filter((s) => s.failed());

  const activeOption = () => document.getElementById(optionId(active()) ?? "");
  const move = (step: number) => {
    const all = options();
    const from = all.indexOf(active() ?? "");
    const start = from < 0 && step < 0 ? 0 : from;
    setPicked(all[(start + step + all.length) % all.length]);
    activeOption()?.scrollIntoView({ block: "nearest" });
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "ArrowDown") move(1);
    else if (e.key === "ArrowUp") move(-1);
    else if (e.key === "Enter") activeOption()?.click();
    else return;
    e.preventDefault();
  };

  return (
    <>
      <div class="-mx-5 -mt-2 flex items-center gap-2.5 border-b border-border px-5 py-2 sm:-mx-6 sm:px-6">
        <Icon name="search" class="text-muted-foreground" />
        <input
          type="text"
          role="combobox"
          aria-label={t("search.title")}
          aria-autocomplete="list"
          aria-expanded={options().length > 0}
          aria-controls={listId}
          aria-activedescendant={optionId(active())}
          placeholder={t("search.title")}
          autocomplete="off"
          spellcheck={false}
          maxLength={100}
          class="h-10 min-w-0 flex-1 bg-transparent text-base text-foreground outline-none placeholder:text-faint-foreground"
          value={text()}
          onInput={(e) => setText(e.currentTarget.value)}
          onKeyDown={onKeyDown}
        />
        <Button
          category="tertiary"
          iconOnly
          icon="close"
          aria-label={t("common.close")}
          onClick={() => props.onClose()}
        />
      </div>
      <div>
        <div
          id={listId}
          role="listbox"
          tabindex="-1"
          aria-label={t("search.results")}
          class="-mx-2 flex max-h-[50vh] flex-col gap-3 overflow-y-auto outline-none empty:hidden"
        >
          <For each={groups()}>
            {(group, i) => (
              <fieldset class="min-w-0" aria-labelledby={`${listId}-g${i()}`}>
                <div
                  id={`${listId}-g${i()}`}
                  class="px-2 pb-1 text-xs font-semibold text-muted-foreground"
                >
                  {t(group.label)}
                </div>
                <For each={group.hits}>
                  {(hit) => (
                    <a
                      href={hit.href}
                      id={optionId(hit.href)}
                      role="option"
                      tabindex="-1"
                      aria-selected={hit.href === active()}
                      class="flex min-h-control items-center gap-4 rounded-md px-2 text-sm text-foreground aria-selected:bg-selected"
                      onMouseMove={() => setPicked(hit.href)}
                      onMouseDown={(e) => e.preventDefault()}
                      onClick={() => props.onPick()}
                    >
                      <span class="max-w-[65%] shrink-0 truncate">{hit.label}</span>
                      <span class="ml-auto min-w-0 truncate text-muted-foreground">
                        {hit.detail}
                      </span>
                    </a>
                  )}
                </For>
              </fieldset>
            )}
          </For>
          <Show when={query()}>
            {(text) => (
              <button
                type="button"
                id={optionId(ASK)}
                role="option"
                tabindex="-1"
                aria-selected={active() === ASK}
                class="flex min-h-control items-center gap-2 rounded-md px-2 text-left text-sm text-foreground aria-selected:bg-selected"
                onMouseMove={() => setPicked(ASK)}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => {
                  props.onPick();
                  ask(text());
                }}
              >
                <Icon name="flow-ai" class="text-muted-foreground" />
                <span class="min-w-0 truncate">{t("search.ask", { text: text() })}</span>
              </button>
            )}
          </Show>
        </div>
        <div role="status" class="text-sm text-muted-foreground">
          <For each={failed()}>
            {(source) => (
              <p class="flex items-center gap-2 py-2 text-error-700">
                <Icon name="error" />
                {t("search.failed", { source: t(source.label) })}
              </p>
            )}
          </For>
          <Show
            when={loading()}
            fallback={
              <Show when={hits().length === 0 && failed().length === 0}>
                <p class="py-2">
                  {query().length < MIN_RECORD_QUERY ? t("search.hint") : t("search.nothingFound")}
                </p>
              </Show>
            }
          >
            <p class="flex items-center gap-2 py-2">
              <Spinner size="sm" />
              {t("search.loading")}
            </p>
          </Show>
        </div>
      </div>
    </>
  );
}

export function AdminSearch(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  fallbackFocus: () => HTMLElement | undefined;
}) {
  let opener: Element | null = null;

  const onShortcut = (e: KeyboardEvent) => {
    if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey || e.key.toLowerCase() !== "k") return;
    e.preventDefault();
    props.onOpenChange(true);
  };
  window.addEventListener("keydown", onShortcut);
  onCleanup(() => window.removeEventListener("keydown", onShortcut));

  createEffect(
    on(
      () => props.open,
      (open) => {
        if (open) opener = document.activeElement;
      },
    ),
  );
  const close = () => {
    props.onOpenChange(false);
    const back = opener;
    setTimeout(() => {
      const target =
        back instanceof HTMLElement && back.isConnected && back !== document.body
          ? back
          : props.fallbackFocus();
      target?.focus();
    });
  };
  const pick = () => {
    props.onOpenChange(false);
    setTimeout(() => document.getElementById("main")?.focus());
  };

  return (
    <Dialog
      open={props.open}
      onOpenChange={close}
      title={t("search.title")}
      hideTitle
      placement="top"
    >
      <SearchPanel onClose={close} onPick={pick} />
    </Dialog>
  );
}
