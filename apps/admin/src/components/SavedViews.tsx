import { Button, buttonClass, ConfirmDialog, Dialog, Icon, Menu, TextField } from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, createUniqueId, on, Show } from "solid-js";
import { errorMessage, t } from "../i18n/index.ts";
import { api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { MAX_VIEW_NAME } from "../lib/saved-views.ts";
import { ApiProblem } from "./CheckoutSettings.tsx";

export type SavedView = Schemas["SavedView"];
export type ViewTask =
  | { kind: "save"; query: string }
  | { kind: "rename" | "remove"; view: SavedView };

const key = (list: string) => tenantKey("saved-views", list);

export function useSavedViews(list: string) {
  const views = createQuery(() => ({
    queryKey: key(list),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/saved-views", {
          params: { header: tenantHeader(), query: { list } },
        }),
      ),
  }));
  return () => views.data?.items ?? [];
}

export function ViewButton(props: {
  open: SavedView | undefined;
  query: string;
  onAsk: (task: ViewTask) => void;
}) {
  return (
    <Show
      when={props.open}
      fallback={
        <Show when={props.query}>
          <Button
            category="tertiary"
            size="small"
            icon="bookmark"
            onClick={() => props.onAsk({ kind: "save", query: props.query })}
          >
            {t("savedViews.save")}
          </Button>
        </Show>
      }
    >
      {(view) => (
        <Menu
          triggerLabel={t("savedViews.edit")}
          triggerClass={buttonClass({ category: "tertiary", size: "small" })}
          trigger={
            <>
              <Icon name="bookmark" />
              {t("savedViews.edit")}
              <Icon name="chevron-down" />
            </>
          }
          items={[
            {
              label: t("savedViews.rename"),
              icon: "pencil",
              onSelect: () => props.onAsk({ kind: "rename", view: view() }),
            },
            {
              label: t("savedViews.remove"),
              icon: "remove",
              onSelect: () => props.onAsk({ kind: "remove", view: view() }),
              danger: true,
            },
          ]}
        />
      )}
    </Show>
  );
}

const openTab = () => {
  const tab = document.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
  return tab?.checkVisibility()
    ? tab
    : document.querySelector<HTMLElement>('[role="tabpanel"] :is(input, button)');
};

export function ViewDialogs(props: {
  list: string;
  task: ViewTask | undefined;
  onSaved: (id: string) => void;
  onClose: () => void;
}) {
  const client = useQueryClient();
  const formId = createUniqueId();
  const [name, setName] = createSignal("");
  const [changed, setChanged] = createSignal(false);
  const creation = submission();
  const run = createMutation(() => ({
    mutationFn: async (task: ViewTask) => {
      const change = async () => {
        if (task.kind === "save") {
          const body = { name: name().trim(), list: props.list, query: task.query };
          const params = { header: creation.header(body) };
          return unwrap(api.POST("/admin/v1/saved-views", { params, body }));
        }
        const params = { header: tenantHeader(), path: { id: task.view.id } };
        const body = { name: name().trim() };
        if (task.kind === "rename")
          await unwrap(api.PATCH("/admin/v1/saved-views/{id}", { params, body }));
        else await unwrap(api.DELETE("/admin/v1/saved-views/{id}", { params }));
        return undefined;
      };
      const made = await change();
      await client.invalidateQueries({ queryKey: key(props.list) });
      return made;
    },
    onSuccess: (made) => {
      if (made) {
        creation.done();
        props.onSaved(made.id);
      }
      setChanged(true);
      props.onClose();
    },
  }));
  createEffect(
    on(
      () => props.task,
      (task) => {
        if (!task) return;
        run.reset();
        setChanged(false);
        setName(task.kind === "rename" ? task.view.name : "");
      },
    ),
  );
  const close = (open: boolean) => {
    if (!open && !run.isPending) props.onClose();
  };
  const returnFocus = () => (changed() ? openTab() : undefined);
  const kind = () => props.task?.kind;
  const removed = () => (props.task?.kind === "remove" ? props.task : undefined);
  const naming = () => kind() === "save" || kind() === "rename";
  const title = () => t(kind() === "rename" ? "savedViews.rename" : "savedViews.save");
  return (
    <>
      <Dialog
        open={naming()}
        onOpenChange={close}
        title={title()}
        description={kind() === "rename" ? undefined : t("savedViews.saveHint")}
        size="sm"
        returnFocus={returnFocus}
        footer={
          <>
            <Button disabled={run.isPending} onClick={() => close(false)}>
              {t("common.cancel")}
            </Button>
            <Button
              type="submit"
              form={formId}
              variant="confirm"
              loading={run.isPending}
              disabled={!name().trim()}
            >
              {t("common.save")}
            </Button>
          </>
        }
      >
        <form
          id={formId}
          class="grid gap-4"
          onSubmit={(event) => {
            event.preventDefault();
            if (props.task && name().trim() && !run.isPending) run.mutate(props.task);
          }}
        >
          <TextField
            label={t("savedViews.name")}
            value={name()}
            onChange={setName}
            maxLength={MAX_VIEW_NAME}
            required
          />
          <ApiProblem error={run.error} />
        </form>
      </Dialog>
      <ConfirmDialog
        open={removed() !== undefined}
        onOpenChange={close}
        title={t("savedViews.remove")}
        description={
          run.error
            ? errorMessage(run.error)
            : t("savedViews.removeHint", { name: removed()?.view.name ?? "" })
        }
        liveDescription
        confirmLabel={t("savedViews.remove")}
        cancelLabel={t("common.cancel")}
        danger
        pending={run.isPending}
        returnFocus={returnFocus}
        onConfirm={() => {
          const task = removed();
          if (task) run.mutate(task);
        }}
      />
    </>
  );
}
