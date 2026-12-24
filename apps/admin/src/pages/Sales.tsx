import {
  Alert,
  Button,
  Card,
  Checkbox,
  ConfirmDialog,
  Dialog,
  EmptyState,
  labelClass,
  linkClass,
  SelectField,
  showToast,
  TextField,
} from "@platform/ui";
import { createInfiniteQuery, createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, Show } from "solid-js";
import { DateTimeField } from "../components/DateTimeField.tsx";
import { DiscountStatus } from "../components/DiscountStatus.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { ProductPicker } from "../components/ProductPicker.tsx";
import { RowButton, RowMenu } from "../components/Row.tsx";
import { contentLocales, errorMessage, formatDate, locale, productName, t } from "../i18n/index.ts";
import { api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { categoryName, flatten } from "../lib/category-tree.ts";
import { discountState } from "../lib/discounts.ts";
import { tenantKey } from "../lib/me.ts";
import {
  CURRENCIES,
  type Currency,
  formatMoney,
  instant,
  minorToInput,
  parseMoney,
  parsePercent,
  toLocalInput,
} from "../lib/money.ts";
import { categoryOptions, useCategoryTree } from "../lib/queries.ts";

type Sale = Schemas["Sale"];
/** `selected`: the chosen categories and/or products (the API accepts both together). */
type Target = "all" | "selected";

interface Form {
  name: string;
  type: "percent" | "fixed";
  percent: string;
  amount: string;
  currency: Currency;
  startsAt: string;
  endsAt: string;
  target: Target;
  categoryIds: string[];
  productIds: string[];
}

const blank = (): Form => ({
  name: "",
  type: "percent",
  percent: "",
  amount: "",
  currency: "CZK",
  startsAt: "",
  endsAt: "",
  target: "all",
  categoryIds: [],
  productIds: [],
});

function fromSale(s: Sale): Form {
  const d = s.discount;
  return {
    name: s.name,
    type: d.type,
    percent: d.type === "percent" ? String(d.basis_points / 100) : "",
    amount: d.type === "fixed" ? minorToInput(d.amount_minor) : "",
    currency: d.type === "fixed" ? d.currency : "CZK",
    startsAt: toLocalInput(s.starts_at),
    endsAt: toLocalInput(s.ends_at),
    target: s.targets.all ? "all" : "selected",
    categoryIds: s.targets.category_ids ?? [],
    productIds: s.targets.product_ids ?? [],
  };
}

const NAMED_TARGETS = 3;

function Targets(props: { names: string[] }) {
  const [all, setAll] = createSignal(false);
  const more = () => props.names.length - NAMED_TARGETS;
  return (
    <p class="wrap-anywhere text-muted-foreground @2xl:text-foreground">
      {(all() ? props.names : props.names.slice(0, NAMED_TARGETS)).join(", ")}{" "}
      <Show when={more() > 0}>
        <button
          type="button"
          class={`relative z-10 min-h-control-sm ${linkClass}`}
          aria-expanded={all()}
          onClick={() => setAll(!all())}
        >
          {all() ? t("common.showLess") : t("sales.andMore", { n: String(more()) })}
        </button>
      </Show>
    </p>
  );
}

export default function Sales() {
  const qc = useQueryClient();
  const categories = useCategoryTree();
  const [editing, setEditing] = createSignal<Sale | "new" | null>(null);
  const [deleting, setDeleting] = createSignal<Sale | null>(null);
  const [form, setForm] = createSignal<Form>(blank());
  const [error, setError] = createSignal<string>();
  const set = (patch: Partial<Form>) => setForm({ ...form(), ...patch });

  const sales = createInfiniteQuery(() => ({
    queryKey: tenantKey("sales"),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/sales", {
          params: { header: tenantHeader(), query: { cursor: pageParam, limit: 50 } },
        }),
      ),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  }));
  const rows = () => sales.data?.pages.flatMap((p) => p.items) ?? [];
  const refresh = () => qc.invalidateQueries({ queryKey: tenantKey("sales") });

  const overlaps = () => sales.data?.pages[0]?.overlaps ?? {};
  const winner = (mine: Sale["discount"], other: Sale["discount"]) => {
    if (mine.type !== "percent" || other.type !== "percent") return "lower";
    if (mine.basis_points === other.basis_points) return "same";
    return mine.basis_points > other.basis_points ? "this" : "other";
  };
  const overlap = (s: Sale) => (
    <For each={overlaps()[s.id]}>
      {(other) => {
        const row = rows().find((r) => r.id === other.id);
        return (
          <p class="mt-1 wrap-anywhere text-xs text-warning-700">
            {t("sales.overlapsWith")}{" "}
            <Show when={row} fallback={other.name}>
              {(target) => (
                <button
                  type="button"
                  class={`relative z-10 ${linkClass}`}
                  onClick={() => open(target())}
                >
                  {other.name}
                </button>
              )}
            </Show>{" "}
            ({formatDate(other.starts_at)} – {other.ends_at ? formatDate(other.ends_at) : "…"}).{" "}
            {t(`sales.wins.${winner(s.discount, other.discount)}`)}
          </p>
        );
      }}
    </For>
  );

  const discountText = (s: Sale) =>
    s.discount.type === "percent"
      ? `−${s.discount.basis_points / 100} %`
      : `−${formatMoney(s.discount.amount_minor, s.discount.currency, locale())}`;
  const targetNames = (s: Sale): string[] => {
    if (s.targets.all) return [t("sales.targetAll")];
    const products = Object.assign({}, ...(sales.data?.pages.map((p) => p.product_names) ?? []));
    const names = [
      ...flatten(categories.data?.items ?? [])
        .filter((r) => s.targets.category_ids?.includes(r.node.id))
        .map((r) => categoryName(r.node, contentLocales())),
      ...(s.targets.product_ids ?? []).flatMap((id) =>
        products[id] ? [productName(products[id])] : [],
      ),
    ];
    return names.length > 0 || categories.isPending ? names : [t("sales.deletedTargets")];
  };
  /** A running sale keeps its start and discount (WP4 rule), so those fields are locked. */
  const locked = () => {
    const e = editing();
    return e !== null && e !== "new" && discountState(e) === "running";
  };

  const create = submission();
  const save = createMutation(() => ({
    // `target` is the sale being edited when Save was pressed (dialogs can change meanwhile).
    mutationFn: (target: Sale | "new") => {
      const f = form();
      const discount =
        f.type === "percent"
          ? { type: "percent" as const, basis_points: parsePercent(f.percent) ?? 0 }
          : {
              type: "fixed" as const,
              amount_minor: parseMoney(f.amount) ?? 0,
              currency: f.currency,
            };
      const body = {
        name: f.name.trim(),
        discount,
        // Untouched times keep their exact instant (the API compares a running sale's start).
        starts_at: instant(f.startsAt, target === "new" ? null : target.starts_at),
        ends_at: instant(f.endsAt, target === "new" ? null : target.ends_at),
        targets:
          f.target === "all"
            ? { all: true }
            : { category_ids: f.categoryIds, product_ids: f.productIds },
      };
      return target === "new"
        ? unwrap(api.POST("/admin/v1/sales", { params: { header: create.header(body) }, body }))
        : unwrap(
            api.PUT("/admin/v1/sales/{id}", {
              params: { header: tenantHeader(), path: { id: target.id } },
              body,
            }),
          );
    },
    onSuccess: async (_, target) => {
      const created = target === "new";
      if (created) create.done();
      if (editing() === target) setEditing(null);
      await refresh();
      showToast({
        title: created ? t("common.created") : t("common.saved"),
        closeLabel: t("common.close"),
      });
    },
    onError: (err, target) => {
      if (editing() === target) setError(errorMessage(err));
    },
  }));

  const remove = createMutation(() => ({
    mutationFn: (id: string) =>
      unwrap(
        api.DELETE("/admin/v1/sales/{id}", { params: { header: tenantHeader(), path: { id } } }),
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

  const open = (s: Sale | "new") => {
    setForm(s === "new" ? blank() : fromSale(s));
    setError(undefined);
    setEditing(s);
  };
  const formId = createUniqueId();
  const newButton = () => (
    <Button variant="confirm" onClick={() => open("new")}>
      {t("sales.new")}
    </Button>
  );
  const valid = () => {
    const f = form();
    const discountOk =
      f.type === "percent" ? parsePercent(f.percent) !== null : parseMoney(f.amount) !== null;
    const targetsOk = f.target === "all" || f.categoryIds.length + f.productIds.length > 0;
    return f.name.trim() !== "" && discountOk && targetsOk;
  };

  return (
    <>
      <PageHeader title={t("sales.title")} description={t("sales.desc")} actions={newButton()} />
      <QueryState query={sales}>
        {() => (
          <Show
            when={rows().length > 0}
            fallback={
              <EmptyState
                icon="tag"
                title={t("sales.emptyTitle")}
                description={t("sales.emptyDesc")}
                action={newButton()}
              />
            }
          >
            <Card
              padding="none"
              footer={
                sales.hasNextPage ? (
                  <Button
                    loading={sales.isFetchingNextPage}
                    onClick={() => void sales.fetchNextPage()}
                  >
                    {t("common.loadMore")}
                  </Button>
                ) : undefined
              }
            >
              <table class={tableClass}>
                <thead>
                  <tr>
                    <Th>{t("sales.name")}</Th>
                    <Th class="hidden @2xl:table-cell">{t("sales.targets")}</Th>
                    <Th class="hidden @2xl:table-cell">{t("sales.state")}</Th>
                    <Th class="text-right">{t("sales.discount")}</Th>
                    <Th srOnly>{t("common.actions")}</Th>
                  </tr>
                </thead>
                <tbody>
                  <For each={rows()}>
                    {(s) => (
                      <tr class="relative hover:bg-subtle">
                        <td class={tdClass}>
                          <RowButton onClick={() => open(s)}>{s.name}</RowButton>
                          <div class="mt-0.5 grid gap-1 @2xl:hidden">
                            <Targets names={targetNames(s)} />
                            <DiscountStatus of={s} />
                          </div>
                          {overlap(s)}
                        </td>
                        <td class={`${tdClass} wrap-anywhere hidden @2xl:table-cell`}>
                          <Targets names={targetNames(s)} />
                        </td>
                        <td class={`${tdClass} hidden @2xl:table-cell`}>
                          <DiscountStatus of={s} />
                        </td>
                        <td
                          class={`${tdClass} figures whitespace-nowrap text-right font-semibold text-heading`}
                        >
                          {discountText(s)}
                        </td>
                        <td class={`${tdClass} w-10 text-right @max-2xl:pl-0`}>
                          <RowMenu
                            name={s.name}
                            items={[
                              { label: t("common.edit"), onSelect: () => open(s) },
                              {
                                label: t("common.delete"),
                                danger: true,
                                onSelect: () => setDeleting(s),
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

      <Dialog
        open={editing() !== null}
        onOpenChange={(o) => !o && setEditing(null)}
        title={editing() === "new" ? t("sales.new") : form().name || t("sales.editTitle")}
        footer={
          <>
            <Button onClick={() => setEditing(null)}>{t("common.cancel")}</Button>
            <Button
              type="submit"
              form={formId}
              variant="confirm"
              loading={save.isPending}
              disabled={!valid()}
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
            const target = editing();
            if (target) save.mutate(target);
          }}
        >
          <Show when={locked()}>
            <Alert tone="info">{t("sales.locked")}</Alert>
          </Show>
          <TextField
            label={t("sales.name")}
            value={form().name}
            onChange={(name) => set({ name })}
            required
            maxLength={200}
          />
          <div class="grid grid-cols-2 gap-4">
            <SelectField
              label={t("sales.discount")}
              disabled={locked()}
              value={form().type}
              options={[
                { value: "percent", label: t("sales.percent") },
                { value: "fixed", label: t("sales.fixed") },
              ]}
              onChange={(v) => set({ type: v as Form["type"] })}
            />
            <Show
              when={form().type === "fixed"}
              fallback={
                <TextField
                  label={t("sales.percentValue")}
                  disabled={locked()}
                  value={form().percent}
                  onChange={(percent) => set({ percent })}
                  inputMode="decimal"
                  inputClass="figures text-right"
                  required
                />
              }
            >
              <div class="grid grid-cols-[1fr_6rem] gap-4">
                <TextField
                  label={t("sales.amount")}
                  disabled={locked()}
                  value={form().amount}
                  onChange={(amount) => set({ amount })}
                  inputMode="decimal"
                  inputClass="figures text-right"
                  required
                />
                <SelectField
                  label={t("sales.currency")}
                  disabled={locked()}
                  value={form().currency}
                  options={CURRENCIES.map((c) => ({ value: c, label: c }))}
                  onChange={(c) => set({ currency: c as Currency })}
                />
              </div>
            </Show>
          </div>
          <div class="grid gap-4 sm:grid-cols-2">
            <DateTimeField
              label={t("sales.startsAt")}
              disabled={locked()}
              hint={t("sales.startsHint")}
              value={form().startsAt}
              onChange={(startsAt) => set({ startsAt })}
            />
            <DateTimeField
              label={t("sales.endsAt")}
              hint={t("sales.endsHint")}
              value={form().endsAt}
              onChange={(endsAt) => set({ endsAt })}
            />
          </div>
          <SelectField
            label={t("sales.targets")}
            value={form().target}
            options={[
              { value: "all", label: t("sales.targetAll") },
              { value: "selected", label: t("sales.targetSelected") },
            ]}
            onChange={(v) => set({ target: v as Target })}
          />
          <Show when={form().target === "selected"}>
            <Show when={categories.isError}>
              <Alert tone="error">{errorMessage(categories.error)}</Alert>
            </Show>
            <fieldset class="flex flex-col gap-2">
              <legend class={`${labelClass} mb-2`}>{t("sales.targetCategories")}</legend>
              <div class="flex max-h-48 flex-col gap-2 overflow-y-auto rounded-md border border-border px-3 py-2">
                <For each={categoryOptions(categories.data?.items ?? [], contentLocales())}>
                  {(c) => (
                    <Checkbox
                      label={c.label}
                      checked={form().categoryIds.includes(c.value)}
                      onChange={(on) =>
                        set({
                          categoryIds: on
                            ? [...form().categoryIds, c.value]
                            : form().categoryIds.filter((x) => x !== c.value),
                        })
                      }
                    />
                  )}
                </For>
              </div>
            </fieldset>
          </Show>
          <Show when={form().target === "selected"}>
            <ProductPicker
              value={form().productIds}
              onChange={(productIds) => set({ productIds })}
            />
          </Show>
          <Show when={error()}>
            <Alert tone="error">{error()}</Alert>
          </Show>
        </form>
      </Dialog>

      <ConfirmDialog
        open={deleting() !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        title={t("sales.deleteTitle", { name: deleting()?.name ?? "" })}
        description={t("sales.deleteDesc")}
        confirmLabel={t("common.delete")}
        cancelLabel={t("common.cancel")}
        danger
        pending={remove.isPending}
        onConfirm={() => {
          const s = deleting();
          if (s) remove.mutate(s.id);
        }}
      />
    </>
  );
}
