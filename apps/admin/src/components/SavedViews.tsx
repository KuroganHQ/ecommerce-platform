import { Button, buttonClass, ConfirmDialog, Dialog, Icon, Menu, TextField } from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, createUniqueId, on, Show } from "solid-js";
import { errorMessage, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { MAX_VIEW_NAME } from "../lib/saved-views.ts";
import { ApiProblem } from "./CheckoutSettings.tsx";

export type SavedView = Schemas["SavedView"];
export type ViewTask = "save" | "rename" | "remove";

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
          <Button category="tertiary" icon="bookmark" onClick={() => props.onAsk("save")}>
            {t("savedViews.save")}
          </Button>
        </Show>
      }
    >
      <Menu
        triggerLabel={t("savedViews.edit")}
        triggerClass={buttonClass({ category: "tertiary" })}
        trigger={
          <>
            <Icon name="bookmark" />
            {t("savedViews.edit")}
            <Icon name="chevron-down" />
          </>
        }
        items={[
          { label: t("savedViews.rename"), onSelect: () => props.onAsk("rename") },
          { label: t("savedViews.remove"), onSelect: () => props.onAsk("remove"), danger: true },
        ]}
      />
    </Show>
  );
}

const openTab = () => document.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');

export function ViewDialogs(props: {
  list: string;
  open: SavedView | undefined;
  query: string;
  task: ViewTask | undefined;
  onClose: () => void;
}) {
  const client = useQueryClient();
  const formId = createUniqueId();
  const [name, setName] = createSignal("");
  const [changed, setChanged] = createSignal(false);
  const run = createMutation(() => ({
    mutationFn: async (task: ViewTask) => {
      const header = tenantHeader();
      const path = { id: props.open?.id ?? "" };
      const body = { name: name().trim() };
      if (task === "save")
        await unwrap(
          api.POST("/admin/v1/saved-views", {
            params: { header },
            body: { ...body, list: props.list, query: props.query },
          }),
        );
      else if (task === "rename")
        await unwrap(api.PATCH("/admin/v1/saved-views/{id}", { params: { header, path }, body }));
      else await unwrap(api.DELETE("/admin/v1/saved-views/{id}", { params: { header, path } }));
      await client.invalidateQueries({ queryKey: key(props.list) });
    },
    onSuccess: () => {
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
        setName(task === "rename" ? (props.open?.name ?? "") : "");
      },
    ),
  );
  const close = (open: boolean) => {
    if (!open && !run.isPending) props.onClose();
  };
  const returnFocus = () => (changed() ? openTab() : undefined);
  const naming = () => props.task === "save" || props.task === "rename";
  const title = () => t(props.task === "rename" ? "savedViews.rename" : "savedViews.save");
  return (
    <>
      <Dialog
        open={naming()}
        onOpenChange={close}
        title={title()}
        description={props.task === "rename" ? undefined : t("savedViews.saveHint")}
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
        open={props.task === "remove"}
        onOpenChange={close}
        title={t("savedViews.remove")}
        description={
          run.error
            ? errorMessage(run.error)
            : t("savedViews.removeHint", { name: props.open?.name ?? "" })
        }
        liveDescription
        confirmLabel={t("savedViews.remove")}
        cancelLabel={t("common.cancel")}
        danger
        pending={run.isPending}
        returnFocus={returnFocus}
        onConfirm={() => run.mutate("remove")}
      />
    </>
  );
}
