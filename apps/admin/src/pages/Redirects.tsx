import {
  Alert,
  Button,
  buttonClass,
  Card,
  ConfirmDialog,
  EmptyState,
  Icon,
  Menu,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { t } from "../i18n/index.ts";
import { api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { refusal } from "../lib/content-api.ts";
import { tenantKey } from "../lib/me.ts";

type Redirect = Schemas["Redirect"];

const wide = "hidden @2xl:table-cell";
const kind = (r: Redirect) => t(r.code === 301 ? "redirects.permanent" : "redirects.temporary");

export default function Redirects() {
  const qc = useQueryClient();
  const [pages, setPages] = createSignal(1);
  const list = createQuery(() => ({
    queryKey: tenantKey("redirects", pages()),
    queryFn: async () => {
      const header = tenantHeader();
      const items: Redirect[] = [];
      let cursor: string | undefined;
      for (let i = 0; i < pages(); i++) {
        const page = await unwrap(
          api.GET("/admin/v1/redirects", { params: { header, query: { limit: 100, cursor } } }),
        );
        items.push(...page.items);
        cursor = page.next_cursor ?? undefined;
        if (!cursor) break;
      }
      return { items, more: Boolean(cursor) };
    },
  }));
  const [from, setFrom] = createSignal("");
  const [to, setTo] = createSignal("");
  const [code, setCode] = createSignal("301");
  const [error, setError] = createSignal<string>();
  const [deleting, setDeleting] = createSignal<Redirect>();
  const [adding, setAdding] = createSignal(false);
  let form: HTMLFormElement | undefined;
  const none = () => list.data?.items.length === 0;
  const openForm = () => {
    setAdding(true);
    form?.querySelector("input")?.focus();
  };
  const closeForm = () => {
    setAdding(false);
    setError(undefined);
  };
  const refresh = () => qc.invalidateQueries({ queryKey: tenantKey("redirects") });
  const creation = submission();

  const create = createMutation(() => ({
    mutationFn: () => {
      const body = { from_path: from().trim(), to_path: to().trim(), code: Number(code()) };
      return unwrap(
        api.POST("/admin/v1/redirects", { params: { header: creation.header(body) }, body }),
      );
    },
    onSuccess: async () => {
      creation.done();
      setFrom("");
      setTo("");
      closeForm();
      await refresh();
      showToast({ title: t("common.created"), closeLabel: t("common.close") });
    },
    onError: (e: unknown) => setError(refusal(e)),
  }));
  const remove = createMutation(() => ({
    mutationFn: (id: string) =>
      unwrap(
        api.DELETE("/admin/v1/redirects/{id}", {
          params: { header: tenantHeader(), path: { id } },
        }),
      ),
    onSuccess: async () => {
      setDeleting(undefined);
      await refresh();
      showToast({ title: t("common.deleted"), closeLabel: t("common.close") });
    },
    onError: (e: unknown) => {
      setDeleting(undefined);
      setError(refusal(e));
    },
  }));

  return (
    <>
      <PageHeader
        title={t("redirects.title")}
        description={t("redirects.description")}
        actions={
          <Show when={list.data && !none() && !adding()}>
            <Button variant="confirm" onClick={openForm}>
              {t("redirects.new")}
            </Button>
          </Show>
        }
      />
      <Show when={error() && !adding() && !none()}>
        <Alert tone="error" class="mb-4">
          {error()}
        </Alert>
      </Show>
      <Show when={adding() || none()}>
        <Card class="mb-6" title={t("redirects.new")}>
          <form
            ref={form}
            aria-label={t("redirects.new")}
            class="grid gap-4 @3xl:grid-cols-[1fr_1fr_15rem_auto] @3xl:items-start"
            onSubmit={(e) => {
              e.preventDefault();
              create.mutate();
            }}
          >
            <TextField
              label={t("redirects.from")}
              description={t("redirects.pathHint")}
              placeholder="/stary-produkt"
              required
              value={from()}
              onChange={setFrom}
              inputClass="figures"
            />
            <TextField
              label={t("redirects.to")}
              description={t("redirects.pathHint")}
              placeholder="/p/novy-produkt"
              required
              value={to()}
              onChange={setTo}
              inputClass="figures"
            />
            <SelectField
              label={t("redirects.code")}
              description={t(
                code() === "301" ? "redirects.permanentHint" : "redirects.temporaryHint",
              )}
              value={code()}
              options={[
                { value: "301", label: t("redirects.permanent") },
                { value: "302", label: t("redirects.temporary") },
              ]}
              onChange={setCode}
            />
            <div class="flex gap-2 @3xl:mt-7">
              <Button type="submit" variant="confirm" loading={create.isPending}>
                {t("common.add")}
              </Button>
              <Show when={!none()}>
                <Button category="tertiary" onClick={closeForm}>
                  {t("common.cancel")}
                </Button>
              </Show>
            </div>
          </form>
          <Show when={error()}>
            <Alert tone="error" class="mt-4">
              {error()}
            </Alert>
          </Show>
        </Card>
      </Show>
      <QueryState query={list}>
        {(data) => (
          <Show
            when={data.items.length > 0}
            fallback={
              <EmptyState
                icon="external-link"
                title={t("redirects.empty")}
                description={t("redirects.emptyDesc")}
              />
            }
          >
            <Card
              padding="none"
              footer={
                data.more ? (
                  <Button onClick={() => setPages(pages() + 1)}>{t("redirects.more")}</Button>
                ) : undefined
              }
            >
              <table class={tableClass} aria-label={t("redirects.title")}>
                <thead>
                  <tr>
                    <Th>
                      <span class="hidden @2xl:inline">{t("redirects.from")}</span>
                      <span class="@2xl:hidden">{t("redirects.title")}</span>
                    </Th>
                    <Th class={wide}>{t("redirects.to")}</Th>
                    <Th class={wide}>{t("redirects.code")}</Th>
                    <Th srOnly>{t("common.actions")}</Th>
                  </tr>
                </thead>
                <tbody>
                  <For each={data.items}>
                    {(r) => (
                      <tr class="hover:bg-subtle">
                        <td class={tdClass}>
                          <span class="text-muted-foreground @2xl:hidden">
                            {t("redirects.fromShort")}:{" "}
                          </span>
                          <span class="font-semibold text-heading wrap-anywhere">
                            {r.from_path}
                          </span>
                          <span class="block wrap-anywhere @2xl:hidden">
                            <span class="text-muted-foreground">{t("redirects.toShort")}: </span>
                            {r.to_path}
                          </span>
                          <span class="block text-xs text-muted-foreground @2xl:hidden">
                            {kind(r)}
                          </span>
                        </td>
                        <td class={`${tdClass} ${wide} wrap-anywhere`}>{r.to_path}</td>
                        <td class={`${tdClass} ${wide} text-muted-foreground`}>{kind(r)}</td>
                        <td class={`${tdClass} w-10 pl-0 text-right`}>
                          <Menu
                            triggerLabel={`${t("common.actions")}: ${r.from_path}`}
                            trigger={<Icon name="ellipsis_v" />}
                            triggerClass={buttonClass({
                              category: "tertiary",
                              size: "small",
                              iconOnly: true,
                            })}
                            items={[
                              {
                                label: t("common.delete"),
                                icon: "remove",
                                danger: true,
                                onSelect: () => setDeleting(r),
                              },
                            ]}
                          />
                        </td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </Card>
          </Show>
        )}
      </QueryState>
      <ConfirmDialog
        open={deleting() !== undefined}
        onOpenChange={(o) => !o && setDeleting(undefined)}
        title={t("redirects.deleteTitle", { path: deleting()?.from_path ?? "" })}
        description={t("redirects.deleteDesc")}
        confirmLabel={t("common.delete")}
        cancelLabel={t("common.cancel")}
        danger
        pending={remove.isPending}
        onConfirm={() => {
          const r = deleting();
          if (r) remove.mutate(r.id);
        }}
      />
    </>
  );
}
