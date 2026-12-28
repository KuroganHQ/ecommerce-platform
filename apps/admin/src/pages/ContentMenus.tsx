import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Card,
  Collapse,
  Dialog,
  EmptyState,
  Icon,
  Menu,
  SelectField,
  showToast,
  Tabs,
  TextField,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Index, Match, Show, Switch } from "solid-js";
import { AiMarks } from "../components/AiMarks.tsx";
import { AssistantLink } from "../components/AssistantLink.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { ProductPicker } from "../components/ProductPicker.tsx";
import { SaveBar } from "../components/SaveBar.tsx";
import { contentLocales, languageInText, locale, productName, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { useOpenRecord } from "../lib/assistant.ts";
import { type Beside, useBeside } from "../lib/beside.ts";
import { categoryName, flatten } from "../lib/category-tree.ts";
import { firstContent, menuName, refusal, useContentPages } from "../lib/content-api.ts";
import {
  type MenuEntry,
  menuFromCategories,
  moveItem,
  removeItem,
  updateMenu,
  validContentHref,
} from "../lib/content-form.ts";
import { tenantKey } from "../lib/me.ts";
import { entryAt, inLanguage, type Languages, type MenuPlace } from "../lib/preview-place.ts";
import { CONTENT_LOCALES, compactI18n } from "../lib/product-form.ts";
import { categoryOptions, useCategoryTree } from "../lib/queries.ts";

type Path = [number] | [number, number];
type LinkType = MenuEntry["link"]["type"];

const LINK_TYPES: readonly LinkType[] = ["category", "product", "page", "url"];

const blank = (): MenuEntry => ({
  link: { type: "category", id: "" },
  label_i18n: {},
  children: [],
});
const targetOf = ({ link }: MenuEntry) => (link.type === "url" ? link.url : link.id);
const withTarget = (e: MenuEntry, type: LinkType, value: string): MenuEntry => ({
  ...e,
  link: type === "url" ? { type, url: value } : { type, id: value },
});
const ownName = (e: MenuEntry) =>
  contentLocales()
    .map((l) => e.label_i18n?.[l]?.trim())
    .find(Boolean);
const clean = (e: MenuEntry): MenuEntry => ({
  ...e,
  label_i18n: compactI18n(e.label_i18n ?? {}),
  children: (e.children ?? []).map(clean),
});

export default function ContentMenus() {
  return (
    <>
      <PageHeader title={t("content.menus")} description={t("content.menusLead")} />
      <MenuEditor />
    </>
  );
}

export function MenuEditor(props: { beside?: Beside<MenuPlace & Languages> }) {
  const qc = useQueryClient();
  const menus = createQuery(() => ({
    queryKey: tenantKey("menus"),
    queryFn: () => unwrap(api.GET("/admin/v1/menus", { params: { header: tenantHeader() } })),
  }));
  const categories = useCategoryTree();
  const pages = useContentPages();
  const [handle, setHandle] = createSignal("main");
  const [drafts, setDrafts] = createSignal<Record<string, MenuEntry[]>>({});
  const [error, setError] = createSignal<string>();
  const [editing, setEditing] = createSignal<{ path: Path; entry: MenuEntry; isNew: boolean }>();
  const [ordering, setOrdering] = createSignal(false);
  const [picked, setPicked] = createSignal<Record<string, string>>({});
  let rows: HTMLOListElement | undefined;

  const key = () => JSON.stringify(tenantKey(handle()));
  const stored = () => menus.data?.items.find((m) => m.handle === handle());
  const items = () => drafts()[key()] ?? stored()?.items ?? [];
  const dirty = () => key() in drafts();
  const setItems = (next: MenuEntry[]) => setDrafts((d) => ({ ...d, [key()]: next }));
  const forget = (k: string) =>
    setDrafts((d) => Object.fromEntries(Object.entries(d).filter(([other]) => other !== k)));

  useOpenRecord(() =>
    stored()
      ? {
          page: "menus",
          id: handle(),
          label: menuName(handle()),
          onSaved: () => {
            forget(key());
            void menus.refetch();
          },
        }
      : undefined,
  );

  const savedNames = () =>
    new Map(
      (menus.data?.items ?? [])
        .flatMap((m) => m.targets)
        .map((target) => [target.id, productName(target.name)]),
    );
  const targetName = ({ link }: MenuEntry): string | null | undefined => {
    if (link.type === "url") return link.url;
    const saved = savedNames().get(link.id);
    if (saved) return saved;
    switch (link.type) {
      case "category": {
        const node = flatten(categories.data?.items ?? []).find((r) => r.node.id === link.id)?.node;
        return node ? categoryName(node, contentLocales()) : categories.data && null;
      }
      case "page": {
        const page = pages.data?.items.find((p) => p.id === link.id);
        return page ? productName(page.title) : pages.data && null;
      }
      case "product":
        return picked()[link.id] ?? null;
    }
  };
  const name = (e: MenuEntry) => ownName(e) ?? targetName(e) ?? t("content.entry");

  const save = createMutation(() => ({
    mutationFn: async (sent: MenuEntry[]) => {
      setError(undefined);
      const now = { key: key(), list: tenantKey("menus"), handle: handle(), sent };
      const params = { header: tenantHeader(), path: { handle: now.handle } };
      const giveBackToTheShop = async () => {
        if (stored()) await unwrap(api.DELETE("/admin/v1/menus/{handle}", { params }));
        return { ...now, menu: undefined };
      };
      if (sent.length === 0) return giveBackToTheShop();
      const body = { items: sent.map(clean) };
      return { ...now, menu: await unwrap(api.PUT("/admin/v1/menus/{handle}", { params, body })) };
    },
    onSuccess: (r) => {
      qc.setQueryData<Schemas["MenuList"]>(r.list, (old) => ({
        items: [
          ...(old?.items ?? []).filter((m) => m.handle !== r.handle),
          ...(r.menu ? [r.menu] : []),
        ],
      }));
      if (drafts()[r.key] === r.sent) forget(r.key);
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
      props.beside?.onSaved();
    },
    onError: (e: unknown) => setError(refusal(e)),
  }));

  useBeside(() => props.beside, {
    ready: () => menus.isSuccess,
    unsaved: () => Object.keys(drafts()).length > 0,
    goTo: async (clicked) => {
      setHandle(clicked.menu);
      if (dirty()) return;
      const { isSuccess } = await menus.refetch();
      const still = props.beside?.place === clicked && handle() === clicked.menu;
      if (!isSuccess || !still || dirty() || editing()) return;
      const names = new Map((stored()?.targets ?? []).map((target) => [target.id, target.name]));
      const shownName = ({ label_i18n, link }: MenuEntry) =>
        inLanguage(label_i18n ?? {}, clicked) ??
        (link.type === "url" ? undefined : inLanguage(names.get(link.id) ?? {}, clicked));
      const path = entryAt(items(), clicked, shownName);
      const [i, j] = path ?? [];
      const top = i === undefined ? undefined : items()[i];
      const entry = j === undefined ? top : top?.children?.[j];
      if (path && entry) setEditing({ path, entry, isNew: false });
    },
  });

  const place = (path: Path, entry: MenuEntry) => {
    const [i, j] = path;
    if (j === undefined)
      return setItems(
        i < items().length ? items().map((e, n) => (n === i ? entry : e)) : [...items(), entry],
      );
    setItems(
      updateMenu(items(), [i], (parent) => {
        const children = parent.children ?? [];
        return {
          ...parent,
          children:
            j < children.length
              ? children.map((c, n) => (n === j ? entry : c))
              : [...children, entry],
        };
      }),
    );
  };
  const siblings = ([i, j]: Path) => (j === undefined ? items() : (items()[i]?.children ?? []));
  const reorder = (path: Path, change: (list: MenuEntry[], at: number) => MenuEntry[]) => {
    const [i, j] = path;
    setItems(
      j === undefined
        ? change(items(), i)
        : updateMenu(items(), [i], (parent) => ({
            ...parent,
            children: change(parent.children ?? [], j),
          })),
    );
  };
  const move = (path: Path, delta: -1 | 1) => {
    reorder(path, (list, n) => moveItem(list, n, delta));
    const to = [...path.slice(0, -1), (path.at(-1) ?? 0) + delta].join("-");
    queueMicrotask(() => {
      const buttons = rows?.querySelectorAll<HTMLButtonElement>(`[data-row="${to}"] [data-move]`);
      const usable = [...(buttons ?? [])].filter((b) => !b.disabled);
      (usable.find((b) => b.dataset.move === String(delta)) ?? usable[0])?.focus();
    });
  };
  const add = (path: Path) => setEditing({ path, entry: blank(), isNew: true });

  const row = (entry: () => MenuEntry, path: Path) => {
    const at = () => path[1] ?? path[0];
    return (
      <div
        class="flex min-h-12 items-center gap-3 py-2 pr-3"
        classList={{ "pl-4": path.length === 1, "pl-10": path.length === 2 }}
      >
        <div class="min-w-0 flex-1">
          <button
            type="button"
            class="rounded-sm text-left text-sm font-semibold text-heading wrap-anywhere hover:text-accent-700 hover:underline"
            onClick={() => setEditing({ path, entry: entry(), isNew: false })}
          >
            {name(entry())}
          </button>
          <p class="text-xs text-muted-foreground wrap-anywhere">
            {t(`content.linkTypes.${entry().link.type}`)}
            <Show when={ownName(entry()) && targetName(entry())}>
              {(target) => <>: {target()}</>}
            </Show>
          </p>
        </div>
        <Show when={targetName(entry()) === null}>
          <Badge tone="warning">{t("content.targetGone")}</Badge>
        </Show>
        <Show when={ordering()}>
          <span class="flex shrink-0 gap-1" data-row={path.join("-")}>
            <For each={[-1, 1] as const}>
              {(delta) => (
                <Button
                  size="small"
                  iconOnly
                  icon={delta < 0 ? "chevron-up" : "chevron-down"}
                  data-move={delta}
                  aria-label={`${t(delta < 0 ? "common.moveUp" : "common.moveDown")}: ${name(entry())}`}
                  disabled={at() === (delta < 0 ? 0 : siblings(path).length - 1)}
                  onClick={() => move(path, delta)}
                />
              )}
            </For>
          </span>
        </Show>
        <Menu
          triggerLabel={`${t("common.actions")}: ${name(entry())}`}
          trigger={<Icon name="ellipsis_v" />}
          triggerClass={buttonClass({ category: "tertiary", size: "small", iconOnly: true })}
          items={[
            {
              label: t("common.edit"),
              icon: "pencil",
              onSelect: () => setEditing({ path, entry: entry(), isNew: false }),
            },
            ...(path.length === 1
              ? [
                  {
                    label: t("content.addChild"),
                    icon: "plus" as const,
                    onSelect: () => add([path[0], entry().children?.length ?? 0]),
                  },
                ]
              : []),
            {
              label: t("common.moveUp"),
              icon: "chevron-up",
              separatorBefore: true,
              disabled: at() === 0,
              onSelect: () => reorder(path, (list, n) => moveItem(list, n, -1)),
            },
            {
              label: t("common.moveDown"),
              icon: "chevron-down",
              disabled: at() === siblings(path).length - 1,
              onSelect: () => reorder(path, (list, n) => moveItem(list, n, 1)),
            },
            {
              label: t("common.remove"),
              icon: "remove",
              danger: true,
              separatorBefore: true,
              onSelect: () => reorder(path, removeItem),
            },
          ]}
        />
      </div>
    );
  };

  const tree = () => categories.data?.items ?? [];
  const empty = () => {
    if (handle() === "footer")
      return (
        <EmptyState
          icon="list-task"
          title={t("content.footerEmpty")}
          description={t("content.footerEmptyDesc")}
          action={addButton("confirm")}
        />
      );
    if (handle() !== "main" || dirty())
      return (
        <EmptyState
          icon="list-task"
          title={t("content.noEntries")}
          description={handle() === "main" ? t("content.headerCleared") : undefined}
          action={addButton("confirm")}
        />
      );
    if (stored())
      return (
        <EmptyState
          icon="list-task"
          title={t("content.headerSavedEmpty")}
          description={t("content.headerSavedEmptyDesc")}
          action={
            <>
              <Button variant="confirm" loading={save.isPending} onClick={() => save.mutate([])}>
                {t("content.showCategories")}
              </Button>
              {addButton()}
            </>
          }
        />
      );
    return (
      <EmptyState
        icon="list-task"
        title={t(tree().length ? "content.headerEmpty" : "content.headerNothing")}
        description={t(tree().length ? "content.headerEmptyDesc" : "content.headerNothingDesc", {
          list: tree()
            .map((c) => categoryName(c, contentLocales()))
            .join(", "),
        })}
        action={
          <>
            <Show
              when={tree().length}
              fallback={
                <A class={buttonClass({ variant: "confirm" })} href="/categories">
                  {t("content.toCategories")}
                </A>
              }
            >
              <Button variant="confirm" onClick={() => setItems(menuFromCategories(tree()))}>
                {t("content.fromCategories")}
              </Button>
            </Show>
            <Button onClick={() => add([0])}>{t("content.fromNothing")}</Button>
          </>
        }
      />
    );
  };
  const addButton = (variant: "default" | "confirm" = "default") => (
    <Button variant={variant} icon="plus" onClick={() => add([items().length])}>
      {t("content.addEntry")}
    </Button>
  );

  const panel = () => (
    <div class="flex flex-col gap-4">
      <p class="text-sm text-muted-foreground">
        {t(
          handle() === "main"
            ? "content.headerLead"
            : handle() === "footer"
              ? "content.footerLead"
              : "content.otherMenuLead",
        )}
        <Show when={items().length}>
          {" "}
          {t("content.menuLanguage", { language: languageInText(locale()) })}
        </Show>
      </p>
      <Show when={error()}>
        <Alert tone="error">{error()}</Alert>
      </Show>
      <Show when={items().length} fallback={<Card>{empty()}</Card>}>
        <div class="flex flex-wrap items-center gap-2">
          <Show
            when={!ordering()}
            fallback={
              <>
                <Button onClick={() => setOrdering(false)}>{t("content.orderDone")}</Button>
                <p class="text-sm text-muted-foreground">{t("content.orderHint")}</p>
              </>
            }
          >
            {addButton()}
            <Show when={items().length > 1 || (items()[0]?.children?.length ?? 0) > 1}>
              <Button onClick={() => setOrdering(true)}>{t("content.order")}</Button>
            </Show>
          </Show>
        </div>
        <Card padding="none">
          <ol ref={rows} aria-label={menuName(handle())} class="divide-y divide-border">
            <Index each={items()}>
              {(entry, i) => (
                <li>
                  {row(entry, [i])}
                  <Show when={entry().children?.length}>
                    <ol class="divide-y divide-border border-t border-border">
                      <Index each={entry().children ?? []}>
                        {(child, j) => <li>{row(child, [i, j])}</li>}
                      </Index>
                    </ol>
                  </Show>
                </li>
              )}
            </Index>
          </ol>
        </Card>
      </Show>
      <Show when={stored()?.items.length}>
        <div class="flex flex-wrap items-center gap-2 text-sm">
          <span class="text-muted-foreground">{t("assistant.translate")}:</span>
          <For each={CONTENT_LOCALES}>
            {(l) => (
              <AssistantLink
                verb="translate"
                nameOnly
                name={t(`common.locale_${l}`)}
                request={t("assistant.ask.menuTranslate", { language: t(`assistant.into_${l}`) })}
              />
            )}
          </For>
        </div>
        <AiMarks entityType="menu" entityId={handle()} />
      </Show>
      <Show when={dirty()}>
        <SaveBar>
          <Button variant="confirm" loading={save.isPending} onClick={() => save.mutate(items())}>
            {t("common.save")}
          </Button>
          <Button
            category="tertiary"
            disabled={save.isPending}
            onClick={() => {
              setError(undefined);
              forget(key());
            }}
          >
            {t("content.discardChanges")}
          </Button>
          <p role="status" class="text-sm text-muted-foreground">
            {t("content.menuUnsaved")}
          </p>
        </SaveBar>
      </Show>
    </div>
  );

  return (
    <>
      <Show when={menus.data} fallback={<QueryState query={menus}>{() => null}</QueryState>}>
        <Tabs
          label={t("content.menus")}
          value={handle()}
          onChange={(next) => {
            setError(undefined);
            setHandle(next);
          }}
          items={[
            ...new Set(["main", "footer", ...(menus.data?.items ?? []).map((m) => m.handle)]),
          ].map((value) => ({ value, label: menuName(value), content: panel }))}
        />
      </Show>
      <Show when={editing()} keyed>
        {(e) => (
          <EntryDialog
            entry={e.entry}
            isNew={e.isNew}
            onClose={() => setEditing(undefined)}
            onPick={(id, name) => setPicked((p) => ({ ...p, [id]: name }))}
            onDone={(entry) => {
              place(e.path, entry);
              setEditing(undefined);
            }}
          />
        )}
      </Show>
    </>
  );
}

function EntryDialog(props: {
  entry: MenuEntry;
  isNew: boolean;
  onClose: () => void;
  onPick: (id: string, name: string) => void;
  onDone: (entry: MenuEntry) => void;
}) {
  const formId = createUniqueId();
  const categories = useCategoryTree();
  const pages = useContentPages();
  const [entry, setEntry] = createSignal(props.entry);
  const [checked, setChecked] = createSignal(false);
  const type = () => entry().link.type;
  const target = () => targetOf(entry());
  const setTarget = (value: string) => setEntry((e) => withTarget(e, e.link.type, value));
  const missingTarget = () => {
    if (type() === "url")
      return validContentHref(target())
        ? undefined
        : t(target() ? "content.hrefHint" : "content.hrefMissing");
    return target() ? undefined : t("content.targetMissing");
  };
  const missingName = () =>
    type() === "url" && !ownName(entry()) ? t("content.entryNameMissing") : undefined;
  const names = () => (
    <div class="grid gap-4 sm:grid-cols-3">
      <For each={CONTENT_LOCALES}>
        {(l, i) => (
          <TextField
            label={t("content.entryName", { language: t(`common.locale_${l}`) })}
            value={entry().label_i18n?.[l] ?? ""}
            onChange={(value) =>
              setEntry((e) => ({ ...e, label_i18n: { ...e.label_i18n, [l]: value } }))
            }
            error={checked() && i() === 0 && missingName()}
            maxLength={100}
          />
        )}
      </For>
    </div>
  );
  const none = { value: "", label: t("content.choose") };
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && props.onClose()}
      title={t(props.isNew ? "content.addEntry" : "content.editEntry")}
      closeLabel={t("common.close")}
      footer={
        <>
          <Button onClick={() => props.onClose()}>{t("common.cancel")}</Button>
          <Button type="submit" form={formId} variant="confirm">
            {t(props.isNew ? "common.add" : "content.done")}
          </Button>
        </>
      }
    >
      <form
        id={formId}
        class="flex flex-col gap-5"
        novalidate
        onSubmit={(e) => {
          e.preventDefault();
          setChecked(true);
          if (!missingTarget() && !missingName()) props.onDone(entry());
        }}
      >
        <SelectField
          label={t("content.linkType")}
          value={type()}
          options={LINK_TYPES.map((value) => ({ value, label: t(`content.linkTypes.${value}`) }))}
          onChange={(v) => {
            setChecked(false);
            setEntry((e) => withTarget(e, LINK_TYPES.find((x) => x === v) ?? "url", ""));
          }}
        />
        <Switch>
          <Match when={type() === "url"}>
            <TextField
              label={t("content.href")}
              value={target()}
              onChange={setTarget}
              description={t("content.hrefHint")}
              error={(checked() || !!target()) && missingTarget()}
            />
          </Match>
          <Match when={type() === "category"}>
            <SelectField
              label={t("content.category")}
              value={target()}
              onChange={setTarget}
              options={[none, ...categoryOptions(categories.data?.items ?? [], contentLocales())]}
              error={checked() && missingTarget()}
            />
          </Match>
          <Match when={type() === "page"}>
            <SelectField
              label={t("content.page")}
              value={target()}
              onChange={setTarget}
              options={[
                none,
                ...(pages.data?.items ?? []).map((p) => ({
                  value: p.id,
                  label: firstContent(p.title),
                })),
              ]}
              error={checked() && missingTarget()}
            />
          </Match>
          <Match when={type() === "product"}>
            <ProductPicker
              value={target() ? [target()] : []}
              onChange={(ids) => setTarget(ids.at(-1) ?? "")}
              onPick={props.onPick}
            />
            <Show when={checked() && missingTarget()}>
              {(message) => (
                <p role="alert" class="text-sm text-error-700">
                  {message()}
                </p>
              )}
            </Show>
          </Match>
        </Switch>
        <Show
          when={type() !== "url"}
          fallback={
            <fieldset class="flex flex-col gap-3">
              <legend class="mb-2 text-sm text-muted-foreground">{t("content.urlNameHint")}</legend>
              {names()}
            </fieldset>
          }
        >
          <Collapse summary={t("content.ownName")} open={Boolean(ownName(props.entry))}>
            <div class="-ml-5 flex flex-col gap-3 pb-2">
              <p class="text-sm text-muted-foreground">{t("content.ownNameHint")}</p>
              {names()}
            </div>
          </Collapse>
        </Show>
      </form>
    </Dialog>
  );
}
