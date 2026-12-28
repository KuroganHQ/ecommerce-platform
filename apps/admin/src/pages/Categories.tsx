import {
  Alert,
  Button,
  buttonClass,
  Card,
  ConfirmDialog,
  Dialog,
  EmptyState,
  Icon,
  labelClass,
  Menu,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Show } from "solid-js";
import { AiMarks } from "../components/AiMarks.tsx";
import { AssistantLink } from "../components/AssistantLink.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { SizeGuideSelect } from "../components/SizeGuideSelect.tsx";
import { contentLocales, errorMessage, plural, t } from "../i18n/index.ts";
import { api, idempotencyKey, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { useOpenRecord } from "../lib/assistant.ts";
import {
  type CategoryMove,
  type CategoryNode,
  categoryName,
  flatten,
  moveDown,
  moveUp,
  type Row,
  subtreeIds,
} from "../lib/category-tree.ts";
import { tenantKey } from "../lib/me.ts";
import { CONTENT_LOCALES, type ContentLocale, slugify } from "../lib/product-form.ts";
import { categoryOptions, useCategoryTree } from "../lib/queries.ts";

type Translation = Schemas["CategoryTranslation"];
type Names = Record<ContentLocale, { name: string; slug: string }>;

const emptyNames = (): Names => ({
  cs: { name: "", slug: "" },
  sk: { name: "", slug: "" },
  en: { name: "", slug: "" },
});

function namesOf(node: CategoryNode | undefined): Names {
  const names = emptyNames();
  for (const tr of node?.translations ?? []) {
    if (tr.locale in names) names[tr.locale as ContentLocale] = { name: tr.name, slug: tr.slug };
  }
  return names;
}

/** Filled locales as translations; keeps descriptions/SEO fields of existing translations. */
function translationsOf(names: Names, existing: readonly Translation[] = []): Translation[] {
  return CONTENT_LOCALES.filter((l) => names[l].name.trim()).map((l) => ({
    ...existing.find((e) => e.locale === l),
    locale: l,
    name: names[l].name.trim(),
    slug: names[l].slug.trim() || slugify(names[l].name),
  }));
}

function NamesFields(props: { names: Names; onChange: (n: Names) => void }) {
  return (
    <div class="flex flex-col gap-4">
      <p class="text-sm text-muted-foreground">{t("categories.nameHint")}</p>
      <For each={CONTENT_LOCALES}>
        {(l) => (
          <div class="grid gap-4 sm:grid-cols-2">
            <TextField
              label={t("categories.name", { locale: l })}
              value={props.names[l].name}
              maxLength={200}
              onChange={(name) =>
                props.onChange({ ...props.names, [l]: { ...props.names[l], name } })
              }
            />
            <TextField
              label={t("categories.slug", { locale: l })}
              value={props.names[l].slug}
              inputClass="figures"
              placeholder={slugify(props.names[l].name)}
              maxLength={200}
              onChange={(slug) =>
                props.onChange({ ...props.names, [l]: { ...props.names[l], slug } })
              }
            />
          </div>
        )}
      </For>
    </div>
  );
}

type Editing =
  | { kind: "create"; parentId: string }
  | { kind: "edit"; node: CategoryNode }
  | { kind: "move"; row: Row }
  | { kind: "delete"; node: CategoryNode };

export default function Categories() {
  const qc = useQueryClient();
  const tree = useCategoryTree();
  const [editing, setEditing] = createSignal<Editing | null>(null);
  const [names, setNames] = createSignal<Names>(emptyNames());
  const [parent, setParent] = createSignal("");
  const [guide, setGuide] = createSignal("");
  const [formError, setFormError] = createSignal<string>();
  const [askedAbout, setAskedAbout] = createSignal<CategoryNode>();
  const [ordering, setOrdering] = createSignal(false);

  const refresh = () => qc.invalidateQueries({ queryKey: tenantKey("categories") });
  const close = () => {
    setEditing(null);
    setFormError(undefined);
  };
  const name = (n: CategoryNode) => categoryName(n, contentLocales());
  const edited = () => {
    const ed = editing();
    return ed?.kind === "edit" ? ed.node : undefined;
  };
  const unsaved = () =>
    JSON.stringify(names()) !== JSON.stringify(namesOf(edited())) ||
    guide() !== (edited()?.size_guide_id ?? "");
  useOpenRecord(() => {
    const node = edited() ?? askedAbout();
    return node && { page: "categories", id: node.id, label: name(node) };
  });
  const toastError = (err: unknown) =>
    showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });

  const create = createMutation(() => ({
    mutationFn: () =>
      unwrap(
        api.POST("/admin/v1/categories", {
          params: { header: idempotencyKey() },
          body: {
            parent_id: parent() || null,
            size_guide_id: guide() || null,
            translations: translationsOf(names()),
          },
        }),
      ),
    onSuccess: async () => {
      close();
      await refresh();
      showToast({ title: t("common.created"), closeLabel: t("common.close") });
    },
    onError: (err) => setFormError(errorMessage(err)),
  }));

  const update = createMutation(() => ({
    mutationFn: (node: CategoryNode) =>
      unwrap(
        api.PUT("/admin/v1/categories/{id}", {
          params: { header: tenantHeader(), path: { id: node.id } },
          body: {
            translations: translationsOf(names(), node.translations),
            image_asset_id: node.image_asset_id ?? null,
            size_guide_id: guide() || null,
          },
        }),
      ),
    onSuccess: async () => {
      close();
      await refresh();
      showToast({ title: t("common.saved"), closeLabel: t("common.close") });
    },
    onError: (err) => setFormError(errorMessage(err)),
  }));

  const move = createMutation(() => ({
    mutationFn: (v: { id: string; body: CategoryMove; button?: "up" | "down" }) =>
      unwrap(
        api.POST("/admin/v1/categories/{id}/move", {
          params: { header: tenantHeader(), path: { id: v.id } },
          body: v.body,
        }),
      ),
    onSuccess: async (_, v) => {
      close();
      await refresh();
      const buttons = document.getElementById(`category-${v.id}`);
      const used = buttons?.querySelector<HTMLElement>(`[data-move="${v.button}"]:enabled`);
      (used ?? buttons?.querySelector<HTMLElement>("button:enabled"))?.focus();
      showToast({ title: t("categories.moved"), closeLabel: t("common.close") });
    },
    onError: toastError,
  }));

  const remove = createMutation(() => ({
    mutationFn: (id: string) =>
      unwrap(
        api.DELETE("/admin/v1/categories/{id}", {
          params: { header: tenantHeader(), path: { id } },
        }),
      ),
    onSuccess: async () => {
      close();
      setAskedAbout(undefined);
      await refresh();
      showToast({ title: t("common.deleted"), closeLabel: t("common.close") });
    },
    onError: (err) => {
      close();
      toastError(err);
    },
  }));

  const doMove = (row: Row, body: CategoryMove | null, button?: "up" | "down") => {
    if (body && !move.isPending) move.mutate({ id: row.node.id, body, button });
  };
  const moveButton = (row: Row, button: "up" | "down") => {
    const body = button === "up" ? moveUp(row) : moveDown(row);
    const label = t(button === "up" ? "common.moveUp" : "common.moveDown");
    return (
      <Button
        iconOnly
        icon={button === "up" ? "chevron-up" : "chevron-down"}
        data-move={button}
        aria-label={`${label}: ${name(row.node)}`}
        title={label}
        disabled={!body}
        onClick={() => doMove(row, body, button)}
      />
    );
  };

  const openCreate = (parentId = "") => {
    setNames(emptyNames());
    setParent(parentId);
    setGuide("");
    setFormError(undefined);
    setEditing({ kind: "create", parentId });
  };

  const openEdit = (node: CategoryNode) => {
    setNames(namesOf(node));
    setGuide(node.size_guide_id ?? "");
    setFormError(undefined);
    setEditing({ kind: "edit", node });
  };
  const formId = createUniqueId();
  const moveFormId = createUniqueId();

  return (
    <>
      <PageHeader
        title={t("categories.title")}
        description={t("categories.lead")}
        actions={
          <Show
            when={!ordering()}
            fallback={
              <Button variant="confirm" onClick={() => setOrdering(false)}>
                {t("categories.orderDone")}
              </Button>
            }
          >
            <Show when={(tree.data?.items.length ?? 0) > 0}>
              <Button onClick={() => setOrdering(true)}>{t("categories.order")}</Button>
            </Show>
            <Button variant="confirm" icon="plus" onClick={() => openCreate()}>
              {t("categories.new")}
            </Button>
          </Show>
        }
      />
      <QueryState query={tree}>
        {(data) => (
          <Show
            when={data.items.length > 0}
            fallback={
              <EmptyState
                icon="list-task"
                title={t("categories.emptyTitle")}
                description={t("categories.emptyDesc")}
                action={
                  <Button variant="confirm" icon="plus" onClick={() => openCreate()}>
                    {t("categories.new")}
                  </Button>
                }
              />
            }
          >
            <Show when={ordering()}>
              <p class="mb-4 text-sm text-muted-foreground">{t("categories.orderHint")}</p>
            </Show>
            <Card class="max-w-3xl" padding="none">
              <ul aria-label={t("categories.treeLabel")}>
                <For each={flatten(data.items)}>
                  {(row) => (
                    <li
                      class="flex min-h-12 items-center gap-3 border-b border-border py-1 pr-2 last:border-b-0 hover:bg-subtle"
                      style={{ "padding-left": `${1 + row.depth * 1.5}rem` }}
                    >
                      <span class="min-w-0 flex-1 text-sm">
                        <Show when={row.depth > 0}>
                          <Icon
                            name="child"
                            size={14}
                            class="mr-1.5 inline text-faint-foreground"
                          />
                        </Show>
                        <button
                          type="button"
                          class="rounded-sm text-left hover:text-accent-700 hover:underline"
                          classList={{
                            "font-semibold text-heading": row.depth === 0,
                            "text-foreground": row.depth > 0,
                          }}
                          onClick={() => openEdit(row.node)}
                        >
                          {name(row.node)}
                        </button>
                        <span class="sr-only">
                          {` (${t("categories.level", { n: row.depth + 1 })})`}
                        </span>
                      </span>
                      <Show when={!ordering()}>
                        <Show
                          when={row.node.product_count > 0}
                          fallback={
                            <span class="text-sm text-muted-foreground">
                              {row.node.children.length > 0
                                ? t("categories.noneHere")
                                : plural("products.count", 0)}
                            </span>
                          }
                        >
                          <A
                            href={`/products?category=${row.node.id}`}
                            class="figures text-sm text-muted-foreground hover:text-accent-700 hover:underline"
                          >
                            {plural("products.count", row.node.product_count)}
                            <span class="sr-only">: {name(row.node)}</span>
                          </A>
                        </Show>
                      </Show>
                      <div id={`category-${row.node.id}`} class="flex shrink-0 gap-1">
                        <Show when={ordering()}>
                          {moveButton(row, "up")}
                          {moveButton(row, "down")}
                        </Show>
                        <Menu
                          triggerLabel={`${t("common.actions")}: ${name(row.node)}`}
                          trigger={<Icon name="ellipsis_v" />}
                          triggerClass={buttonClass({
                            category: "tertiary",
                            size: "small",
                            iconOnly: true,
                          })}
                          items={[
                            {
                              label: t("common.edit"),
                              icon: "pencil",
                              onSelect: () => openEdit(row.node),
                            },
                            {
                              label: t("categories.addBelow"),
                              icon: "plus",
                              onSelect: () => openCreate(row.node.id),
                            },
                            {
                              label: t("common.moveUp"),
                              icon: "chevron-up",
                              separatorBefore: true,
                              disabled: !moveUp(row),
                              onSelect: () => doMove(row, moveUp(row)),
                            },
                            {
                              label: t("common.moveDown"),
                              icon: "chevron-down",
                              disabled: !moveDown(row),
                              onSelect: () => doMove(row, moveDown(row)),
                            },
                            {
                              label: t("categories.moveTo"),
                              icon: "list-task",
                              onSelect: () => {
                                setParent(row.parentId ?? "");
                                setEditing({ kind: "move", row });
                              },
                            },
                            {
                              label: t("common.delete"),
                              icon: "remove",
                              danger: true,
                              separatorBefore: true,
                              onSelect: () => setEditing({ kind: "delete", node: row.node }),
                            },
                          ]}
                        />
                      </div>
                    </li>
                  )}
                </For>
              </ul>
            </Card>
          </Show>
        )}
      </QueryState>

      <Dialog
        open={editing()?.kind === "create" || editing()?.kind === "edit"}
        onOpenChange={(open) => !open && close()}
        title={(() => {
          const node = edited();
          return node ? name(node) : t("categories.new");
        })()}
        footer={
          <>
            <Button onClick={close}>{t("common.cancel")}</Button>
            <Button
              type="submit"
              form={formId}
              variant="confirm"
              loading={create.isPending || update.isPending}
              disabled={!CONTENT_LOCALES.some((l) => names()[l].name.trim())}
            >
              {editing()?.kind === "edit" ? t("common.save") : t("common.create")}
            </Button>
          </>
        }
      >
        <form
          id={formId}
          class="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            const ed = editing();
            if (ed?.kind === "edit") update.mutate(ed.node);
            else create.mutate();
          }}
        >
          <Show when={editing()?.kind === "create"}>
            <SelectField
              label={t("categories.parent")}
              value={parent()}
              options={[
                { value: "", label: t("categories.topLevel") },
                ...categoryOptions(tree.data?.items ?? [], contentLocales()),
              ]}
              onChange={setParent}
            />
          </Show>
          <NamesFields names={names()} onChange={setNames} />
          <SizeGuideSelect
            value={guide()}
            onChange={setGuide}
            none={t("sizeGuide.noneHere")}
            noneHint={t("sizeGuide.categoryHint")}
          />
          <Show when={edited()}>
            {(node) => {
              const link = (name: string, request: string, verb?: "translate") => (
                <AssistantLink
                  nameOnly
                  verb={verb}
                  name={name}
                  request={request}
                  disabled={unsaved()}
                  onAsk={() => {
                    setAskedAbout(node());
                    close();
                  }}
                />
              );
              return (
                <div class="flex flex-col gap-2 border-t border-border pt-4 text-sm">
                  <div class="flex flex-wrap items-center gap-2">
                    <span class={labelClass}>{t("assistant.write")}:</span>
                    {link(t("ai.field_description_html"), t("assistant.ask.categoryDescription"))}
                    {link(t("assistant.seoTexts"), t("assistant.ask.categorySeo"))}
                  </div>
                  <div class="flex flex-wrap items-center gap-2">
                    <span class={labelClass}>{t("assistant.translate")}:</span>
                    <For each={CONTENT_LOCALES}>
                      {(l) =>
                        link(
                          t(`common.locale_${l}`),
                          t("assistant.ask.categoryTranslate", {
                            language: t(`assistant.into_${l}`),
                          }),
                          "translate",
                        )
                      }
                    </For>
                  </div>
                  <p class="text-muted-foreground">
                    {unsaved() ? t("assistant.unsavedFirst") : t("assistant.closesDialog")}
                  </p>
                  <AiMarks entityType="category" entityId={node().id} />
                </div>
              );
            }}
          </Show>
          <Show when={formError()}>
            <Alert tone="error">{formError()}</Alert>
          </Show>
        </form>
      </Dialog>

      <Dialog
        open={editing()?.kind === "move"}
        onOpenChange={(open) => !open && close()}
        title={(() => {
          const ed = editing();
          return t("categories.moveTitle", { name: ed?.kind === "move" ? name(ed.row.node) : "" });
        })()}
        size="sm"
        footer={
          <>
            <Button onClick={close}>{t("common.cancel")}</Button>
            <Button type="submit" form={moveFormId} variant="confirm" loading={move.isPending}>
              {t("common.save")}
            </Button>
          </>
        }
      >
        {(() => {
          const ed = editing();
          if (ed?.kind !== "move") return null;
          return (
            <form
              id={moveFormId}
              class="flex flex-col gap-4"
              onSubmit={(e) => {
                e.preventDefault();
                // Larger positions append at the end of the new siblings.
                doMove(ed.row, { parent_id: parent() || null, position: 1_000_000 });
              }}
            >
              <SelectField
                label={t("categories.parent")}
                value={parent()}
                options={[
                  { value: "", label: t("categories.topLevel") },
                  ...categoryOptions(
                    tree.data?.items ?? [],
                    contentLocales(),
                    subtreeIds(ed.row.node),
                  ),
                ]}
                onChange={setParent}
              />
            </form>
          );
        })()}
      </Dialog>

      <ConfirmDialog
        open={editing()?.kind === "delete"}
        onOpenChange={(open) => !open && close()}
        title={(() => {
          const ed = editing();
          return t("categories.deleteTitle", { name: ed?.kind === "delete" ? name(ed.node) : "" });
        })()}
        description={t("categories.deleteDesc")}
        confirmLabel={t("common.delete")}
        cancelLabel={t("common.cancel")}
        danger
        pending={remove.isPending}
        onConfirm={() => {
          const ed = editing();
          if (ed?.kind === "delete") remove.mutate(ed.node.id);
        }}
      />
    </>
  );
}
