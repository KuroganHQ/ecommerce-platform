import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Card,
  Checkbox,
  Collapse,
  ConfirmDialog,
  Dialog,
  EmptyState,
  Icon,
  Menu,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Show } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { parameterName } from "../components/ParameterValues.tsx";
import { errorMessage, locale, plural, t } from "../i18n/index.ts";
import { api, idempotencyKey, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { CONTENT_LOCALES, codify, compactI18n } from "../lib/product-form.ts";
import { useParameters } from "../lib/queries.ts";

type Parameter = Schemas["ParameterRow"];
type Kind = Schemas["ParameterKind"];
type Input = Schemas["ParameterInput"];
const KINDS: Kind[] = ["text", "number", "bool"];

const blank = (): Input => ({
  key: "",
  kind: "text",
  name_i18n: {},
  unit: null,
  filterable: false,
});

/** "Number (cm)": the type in words. */
const kindName = (p: Parameter) =>
  t(`parameters.kind_${p.kind}`) + (p.kind === "number" && p.unit ? ` (${p.unit})` : "");

export default function Parameters() {
  const qc = useQueryClient();
  const list = useParameters();
  const [form, setForm] = createSignal<Input>(blank());
  const [editing, setEditing] = createSignal<Parameter | "new" | null>(null);
  const [deleting, setDeleting] = createSignal<Parameter | null>(null);
  const [error, setError] = createSignal<string>();

  const byName = (items: Parameter[]) =>
    [...items].sort((a, b) => parameterName(a).localeCompare(parameterName(b), locale()));
  const refresh = () => qc.invalidateQueries({ queryKey: tenantKey("parameters") });
  const open = (p: Parameter | "new") => {
    setForm(
      p === "new"
        ? blank()
        : {
            key: p.key,
            kind: p.kind,
            name_i18n: p.name_i18n,
            unit: p.unit ?? null,
            filterable: p.filterable,
          },
    );
    setError(undefined);
    setEditing(p);
  };

  const save = createMutation(() => ({
    mutationFn: () => {
      const f = form();
      const body: Input = {
        ...f,
        key: f.key.trim() || codify(Object.values(f.name_i18n)[0] ?? ""),
        name_i18n: compactI18n(f.name_i18n),
        unit: f.unit?.trim() || null,
      };
      const current = editing();
      return current === "new" || current === null
        ? unwrap(api.POST("/admin/v1/parameters", { params: { header: idempotencyKey() }, body }))
        : unwrap(
            api.PUT("/admin/v1/parameters/{id}", {
              params: { header: tenantHeader(), path: { id: current.id } },
              body,
            }),
          );
    },
    onSuccess: async () => {
      const created = editing() === "new";
      setEditing(null);
      await refresh();
      showToast({
        title: created ? t("common.created") : t("common.saved"),
        closeLabel: t("common.close"),
      });
    },
    onError: (err) => setError(errorMessage(err)),
  }));

  const remove = createMutation(() => ({
    mutationFn: (id: string) =>
      unwrap(
        api.DELETE("/admin/v1/parameters/{id}", {
          params: { header: tenantHeader(), path: { id } },
        }),
      ),
    onSuccess: async () => {
      setDeleting(null);
      await refresh();
      showToast({ title: t("common.deleted"), closeLabel: t("common.close") });
    },
    onError: (err) => {
      setDeleting(null);
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
    },
  }));

  const formId = createUniqueId();
  const newButton = () => (
    <Button variant="confirm" onClick={() => open("new")}>
      {t("parameters.new")}
    </Button>
  );

  return (
    <>
      <PageHeader
        title={t("parameters.title")}
        description={t("parameters.lead")}
        actions={newButton()}
      />
      <QueryState query={list}>
        {(page) => (
          <Show
            when={page.items.length > 0}
            fallback={
              <EmptyState
                icon="filter"
                title={t("parameters.emptyTitle")}
                description={t("parameters.emptyDesc")}
                action={newButton()}
              />
            }
          >
            <Show when={page.truncated}>
              <Alert tone="warning" class="mb-4">
                {t("parameters.truncated", { count: page.items.length })}
              </Alert>
            </Show>
            <Card padding="none">
              <div class="overflow-x-auto">
                <table class={tableClass}>
                  <thead>
                    <tr>
                      <Th>{t("products.colName")}</Th>
                      <Th class="hidden @2xl:table-cell">{t("parameters.kind")}</Th>
                      <Th class="hidden @2xl:table-cell">{t("parameters.inShop")}</Th>
                      <Th class="text-right">{t("parameters.products")}</Th>
                      <Th srOnly>{t("common.actions")}</Th>
                    </tr>
                  </thead>
                  <tbody>
                    <For each={byName(page.items)}>
                      {(p) => (
                        <tr class="hover:bg-subtle">
                          <td class={tdClass}>
                            <button
                              type="button"
                              class="rounded-sm text-left font-semibold text-heading hover:text-accent-700 hover:underline"
                              onClick={() => open(p)}
                            >
                              {parameterName(p)}
                            </button>
                            <span class="block text-sm text-muted-foreground @2xl:hidden">
                              {kindName(p)}
                              <Show when={p.filterable}> · {t("parameters.filter")}</Show>
                            </span>
                          </td>
                          <td class={`${tdClass} hidden @2xl:table-cell`}>{kindName(p)}</td>
                          <td class={`${tdClass} hidden @2xl:table-cell`}>
                            <Show
                              when={p.filterable}
                              fallback={
                                <span class="text-muted-foreground">
                                  {t("parameters.onProduct")}
                                </span>
                              }
                            >
                              <Badge tone="info">{t("parameters.filter")}</Badge>
                            </Show>
                          </td>
                          <td class={`${tdClass} figures text-right`}>{p.product_count}</td>
                          <td class={`${tdClass} w-10 pl-0 text-right`}>
                            <Menu
                              triggerLabel={`${t("common.actions")}: ${parameterName(p)}`}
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
                                  onSelect: () => open(p),
                                },
                                {
                                  label: t("common.delete"),
                                  icon: "remove",
                                  danger: true,
                                  separatorBefore: true,
                                  onSelect: () => setDeleting(p),
                                },
                              ]}
                            />
                          </td>
                        </tr>
                      )}
                    </For>
                  </tbody>
                </table>
              </div>
            </Card>
          </Show>
        )}
      </QueryState>

      <Dialog
        open={editing() !== null}
        onOpenChange={(o) => !o && setEditing(null)}
        title={editing() === "new" ? t("parameters.new") : t("parameters.editTitle")}
        footer={
          <>
            <Button onClick={() => setEditing(null)}>{t("common.cancel")}</Button>
            <Button
              type="submit"
              form={formId}
              variant="confirm"
              loading={save.isPending}
              disabled={Object.keys(compactI18n(form().name_i18n)).length === 0}
            >
              {editing() === "new" ? t("common.create") : t("common.save")}
            </Button>
          </>
        }
      >
        <form
          id={formId}
          class="flex flex-col gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            save.mutate();
          }}
        >
          <For each={CONTENT_LOCALES}>
            {(l) => (
              <TextField
                label={t("parameters.name", { locale: l })}
                value={form().name_i18n[l] ?? ""}
                maxLength={100}
                onChange={(v) => setForm({ ...form(), name_i18n: { ...form().name_i18n, [l]: v } })}
              />
            )}
          </For>
          <SelectField
            label={t("parameters.kind")}
            value={form().kind}
            options={KINDS.map((k) => ({ value: k, label: t(`parameters.kind_${k}`) }))}
            onChange={(v) => setForm({ ...form(), kind: v as Kind })}
          />
          <Show when={form().kind === "number"}>
            <TextField
              label={t("parameters.unit")}
              description={t("parameters.unitHint")}
              value={form().unit ?? ""}
              maxLength={20}
              onChange={(v) => setForm({ ...form(), unit: v })}
            />
          </Show>
          <Checkbox
            label={t("parameters.filterable")}
            checked={form().filterable ?? false}
            onChange={(v) => setForm({ ...form(), filterable: v })}
          />
          <Collapse summary={t("parameters.advanced")}>
            <TextField
              label={t("parameters.key")}
              description={t("parameters.keyHint")}
              value={form().key}
              inputClass="figures"
              placeholder={codify(Object.values(compactI18n(form().name_i18n))[0] ?? "")}
              maxLength={64}
              onChange={(v) => setForm({ ...form(), key: v })}
            />
          </Collapse>
          <Show when={error()}>
            <Alert tone="error">{error()}</Alert>
          </Show>
        </form>
      </Dialog>

      <ConfirmDialog
        open={deleting() !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        title={t("parameters.deleteTitle", {
          name: deleting() ? parameterName(deleting() as Parameter) : "",
        })}
        description={plural("parameters.deleteDesc", deleting()?.product_count ?? 0)}
        confirmLabel={t("common.delete")}
        cancelLabel={t("common.cancel")}
        danger
        pending={remove.isPending}
        onConfirm={() => {
          const p = deleting();
          if (p) remove.mutate(p.id);
        }}
      />
    </>
  );
}
