import { Icon } from "@platform/ui";
import { createEffect, createMemo, createSignal, For, on, Show } from "solid-js";
import { t } from "../../../i18n/index.ts";
import { type EditorFile, foldersOf, treeRows } from "../../../lib/theme-code.ts";

export function FileTree(props: {
  files: readonly EditorFile[];
  current: string | undefined;
  onOpen: (path: string) => void;
}) {
  const [open, setOpen] = createSignal<ReadonlySet<string>>(new Set(["src/"]));
  const [at, setAt] = createSignal<string>();
  const rows = createMemo(() => treeRows(props.files, open()));
  const paths = createMemo(() => rows().map((r) => r.path));
  const byPath = createMemo(() => new Map(rows().map((r) => [r.path, r])));
  const stop = () => {
    const chosen = at() ?? props.current;
    return chosen && byPath().has(chosen) ? chosen : paths()[0];
  };
  let tree!: HTMLDivElement;
  const rowOf = (path: string) =>
    tree.querySelector<HTMLElement>(`[data-path="${CSS.escape(path)}"]`);
  const show = (path: string) => {
    const list = tree.parentElement;
    const [row, box] = [rowOf(path)?.getBoundingClientRect(), list?.getBoundingClientRect()];
    if (list && row && box && (row.top < box.top || row.bottom > box.bottom))
      list.scrollTop += row.top - box.top - box.height / 2;
  };

  createEffect(
    on(
      () => props.current,
      (path) => {
        if (!path) return;
        setOpen((all) => new Set([...all, ...foldersOf(path)]));
        setAt(path);
        requestAnimationFrame(() => show(path));
      },
    ),
  );
  const toggle = (path: string, to: boolean) =>
    setOpen((all) => {
      const next = new Set(all);
      if (to) next.add(path);
      else next.delete(path);
      return next;
    });
  const go = (path: string | undefined) => {
    if (!path) return;
    setAt(path);
    rowOf(path)?.focus();
  };
  const press = (path: string) => {
    setAt(path);
    const row = byPath().get(path);
    if (row?.file) props.onOpen(path);
    else toggle(path, !row?.open);
  };
  const keys = (e: KeyboardEvent) => {
    const path = stop();
    const row = path ? byPath().get(path) : undefined;
    if (!path || !row || e.ctrlKey || e.metaKey || e.altKey) return;
    const i = paths().indexOf(path);
    const parent = foldersOf(path.replace(/\/$/, "")).at(-1);
    const act: Record<string, () => void> = {
      ArrowDown: () => go(paths()[i + 1]),
      ArrowUp: () => go(paths()[i - 1]),
      Home: () => go(paths()[0]),
      End: () => go(paths().at(-1)),
      ArrowRight: () => {
        if (row.open === false) toggle(path, true);
        else if (row.open) go(paths()[i + 1]);
      },
      ArrowLeft: () => {
        if (row.open) toggle(path, false);
        else go(parent);
      },
      Enter: () => press(path),
      " ": () => press(path),
    };
    const run = act[e.key];
    if (!run) return;
    e.preventDefault();
    run();
  };
  return (
    <div
      ref={tree}
      role="tree"
      aria-label={t("themes.code.files")}
      class="flex flex-col p-2 text-sm"
      onKeyDown={keys}
    >
      <For each={paths()}>
        {(path) => {
          const row = createMemo(() => byPath().get(path));
          const file = () => row()?.file;
          const chosen = () => path === props.current;
          return (
            <div
              role="treeitem"
              data-path={path}
              tabIndex={path === stop() ? 0 : -1}
              aria-level={row()?.level}
              aria-expanded={row()?.open}
              aria-selected={chosen()}
              class={`flex min-h-control-sm cursor-pointer items-center gap-1.5 rounded-sm py-1 pr-2 ${
                chosen() ? "bg-selected font-semibold text-heading" : "hover:bg-muted"
              }`}
              style={{ "padding-left": `${((row()?.level ?? 1) - 1) * 0.875 + 0.375}rem` }}
              onClick={() => press(path)}
              onKeyDown={() => {}}
            >
              <Show when={!file()}>
                <Icon name={row()?.open ? "chevron-down" : "chevron-right"} size={14} />
              </Show>
              <span class={`min-w-0 truncate ${file()?.unused ? "text-muted-foreground" : ""}`}>
                {row()?.name}
              </span>
              <Show when={file()?.locked}>
                <Icon name="lock" size={12} label={t("themes.code.locked")} />
              </Show>
              <Show when={file()?.mark || row()?.holdsChanges}>
                <span class="ml-auto size-2 shrink-0 rounded-full bg-primary">
                  <span class="sr-only">{t("themes.code.unsaved")}</span>
                </span>
              </Show>
            </div>
          );
        }}
      </For>
    </div>
  );
}
