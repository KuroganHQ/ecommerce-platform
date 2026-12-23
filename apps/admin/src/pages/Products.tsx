import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Card,
  Checkbox,
  EmptyState,
  SearchBox,
  SelectField,
  showToast,
  type Tone,
} from "@platform/ui";
import { A, useSearchParams } from "@solidjs/router";
import { createInfiniteQuery, createMutation, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, on, onCleanup, Show } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { ProductThumb } from "../components/ProductThumb.tsx";
import { contentLocales, errorMessage, locale, plural, productName, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { formatMoney } from "../lib/money.ts";
import { categoryOptions, useCategoryTree } from "../lib/queries.ts";

type Status = Schemas["ProductStatus"];
type Product = Schemas["ProductSummary"];
export const STATUSES: Status[] = ["draft", "active", "archived"];

export const statusTone: Record<Status, Tone> = {
  draft: "neutral",
  active: "success",
  archived: "neutral",
};

/** The API's limit for one status change. */
const MAX_STATUS = 100;

const str = (v: string | string[] | undefined) => (Array.isArray(v) ? v[0] : v) ?? "";

function price(p: Product): string {
  if (p.price_from == null || !p.currency) return t("prices.notSold");
  const amount = formatMoney(p.price_from, p.currency, locale());
  return p.price_varies ? t("products.priceFrom", { price: amount }) : amount;
}

function Stock(props: { product: Product }) {
  return (
    <Show
      when={props.product.stock != null}
      fallback={<span class="text-muted-foreground">{t("inventory.untracked")}</span>}
    >
      <Show
        when={(props.product.stock ?? 0) > 0}
        fallback={<Badge tone="warning">{t("inventory.soldOut")}</Badge>}
      >
        {props.product.stock}
      </Show>
    </Show>
  );
}

export default function Products() {
  const qc = useQueryClient();
  const [params, setParams] = useSearchParams();
  const [search, setSearch] = createSignal(str(params.q));
  const [selected, setSelected] = createSignal<ReadonlySet<string>>(new Set());
  const [refused, setRefused] = createSignal<{ name: string; reason: string }[]>([]);
  const categories = useCategoryTree();

  // Debounce the search box into the URL (the URL drives the query).
  createEffect(
    on(
      search,
      (value) => {
        const timer = setTimeout(() => setParams({ q: value.trim() || undefined }), 300);
        onCleanup(() => clearTimeout(timer));
      },
      { defer: true },
    ),
  );

  const filters = () => ({
    q: str(params.q) || undefined,
    status: (STATUSES as string[]).includes(str(params.status))
      ? (str(params.status) as Status)
      : undefined,
    category_id: str(params.category) || undefined,
  });

  const products = createInfiniteQuery(() => ({
    queryKey: tenantKey("products", filters()),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/products", {
          params: {
            header: tenantHeader(),
            query: { ...filters(), limit: 50, cursor: pageParam },
          },
        }),
      ),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  }));

  const hasFilters = () => Boolean(params.q || params.status || params.category);
  const rows = () => products.data?.pages.flatMap((p) => p.items) ?? [];
  /** Only what the list shows can be changed: another filter drops the rest. */
  const chosen = () => rows().filter((p) => selected().has(p.id));
  const select = (ids: string[], on: boolean) => {
    const next = new Set(chosen().map((p) => p.id));
    for (const id of ids) on ? next.add(id) : next.delete(id);
    setSelected(next);
  };

  const setStatus = createMutation(() => ({
    mutationFn: async ({ status, items }: { status: Status; items: Product[] }) => {
      const results: Schemas["ProductStatusItem"][] = [];
      for (let i = 0; i < items.length; i += MAX_STATUS) {
        const ids = items.slice(i, i + MAX_STATUS).map((p) => p.id);
        const answer = await unwrap(
          api.POST("/admin/v1/products/status", {
            params: { header: tenantHeader() },
            body: { ids, status },
          }),
        );
        results.push(...answer.items);
      }
      return results;
    },
    onSuccess: (results, { status, items }) => {
      const failed = results.flatMap((r) => (r.error ? [{ id: r.id, error: r.error }] : []));
      setRefused(
        failed.map(({ id, error }) => {
          const p = items.find((x) => x.id === id);
          return {
            name: p ? productName(p.name) : id,
            reason:
              status === "active" && p?.variant_count === 0
                ? t("products.needsVariant")
                : errorMessage(new ApiError(error.status, error.code)),
          };
        }),
      );
      setSelected(new Set(failed.map((f) => f.id)));
      const changed = results.length - failed.length;
      if (changed > 0)
        showToast({ title: plural("products.changed", changed), closeLabel: t("common.close") });
    },
    onError: (err) =>
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") }),
    onSettled: async () => {
      qc.removeQueries({ queryKey: tenantKey("product") });
      await qc.invalidateQueries({ queryKey: tenantKey("products") });
    },
  }));
  const change = (status: Status) => {
    setRefused([]);
    setStatus.mutate({ status, items: chosen() });
  };
  const statusButton = (status: Status, label: string) => (
    <Button
      loading={setStatus.isPending && setStatus.variables?.status === status}
      disabled={setStatus.isPending}
      onClick={() => change(status)}
    >
      {label}
    </Button>
  );

  return (
    <>
      <PageHeader
        title={t("products.title")}
        actions={
          <A href="/products/new" class={buttonClass({ variant: "confirm" })}>
            {t("products.new")}
          </A>
        }
      />
      {/* Filter bar (Pajamas list page): search grows, selects keep their size. */}
      <div class="mb-4 flex flex-wrap items-center gap-2">
        <SearchBox
          class="min-w-60 flex-1 basis-full @2xl:basis-0"
          label={t("products.search")}
          placeholder={t("products.search")}
          clearLabel={t("common.clearSearch")}
          value={search()}
          onChange={setSearch}
        />
        <SelectField
          class="min-w-0 flex-1 @2xl:w-40 @2xl:flex-none"
          hideLabel
          label={t("products.status")}
          value={str(params.status)}
          options={[
            { value: "", label: t("products.allStatuses") },
            ...STATUSES.map((s) => ({ value: s, label: t(`status.${s}`) })),
          ]}
          onChange={(v) => setParams({ status: v || undefined })}
        />
        <SelectField
          class="min-w-0 flex-1 @2xl:w-52 @2xl:flex-none"
          hideLabel
          label={t("products.category")}
          value={str(params.category)}
          options={[
            { value: "", label: t("products.allCategories") },
            ...categoryOptions(categories.data?.items ?? [], contentLocales()),
          ]}
          onChange={(v) => setParams({ category: v || undefined })}
        />
        <Show when={hasFilters()}>
          <Button
            category="tertiary"
            onClick={() => {
              setSearch("");
              setParams({ q: undefined, status: undefined, category: undefined });
            }}
          >
            {t("products.clearFilters")}
          </Button>
        </Show>
      </div>
      <Show when={refused().length > 0}>
        <Alert
          tone="warning"
          live
          class="mb-4"
          title={plural("products.refused", refused().length)}
          dismissLabel={t("common.close")}
          onDismiss={() => setRefused([])}
        >
          <ul class="flex flex-col gap-1">
            <For each={refused()}>
              {(r) => (
                <li>
                  {r.name}: {r.reason}
                </li>
              )}
            </For>
          </ul>
        </Alert>
      </Show>
      <QueryState query={products}>
        {() => (
          <Show
            when={rows().length > 0}
            fallback={
              <Show
                when={hasFilters()}
                fallback={
                  <EmptyState
                    icon="package"
                    title={t("products.emptyTitle")}
                    description={t("products.emptyDesc")}
                    action={
                      <A href="/products/new" class={buttonClass({ variant: "confirm" })}>
                        {t("products.new")}
                      </A>
                    }
                  />
                }
              >
                <EmptyState icon="search" title={t("products.noMatches")} />
              </Show>
            }
          >
            <Show when={chosen().length > 0}>
              <section
                aria-label={t("products.selection")}
                class="sticky top-0 z-10 mb-4 flex flex-wrap items-center gap-2 rounded-lg border border-border bg-subtle px-3 py-2"
              >
                <p class="mr-2 text-sm font-semibold text-heading" aria-live="polite">
                  {t("products.selected", { n: String(chosen().length) })}
                </p>
                {statusButton("active", t("products.activate"))}
                {statusButton("draft", t("products.toDraft"))}
                {statusButton("archived", t("products.archive"))}
                <Button category="tertiary" onClick={() => setSelected(new Set())}>
                  {t("products.clearSelection")}
                </Button>
              </section>
            </Show>
            <Card
              padding="none"
              footer={
                <Show
                  when={products.hasNextPage}
                  fallback={
                    <p class="text-sm text-muted-foreground">
                      {plural("products.count", rows().length)}
                    </p>
                  }
                >
                  <Button
                    loading={products.isFetchingNextPage}
                    onClick={() => void products.fetchNextPage()}
                  >
                    {t("common.loadMore")}
                  </Button>
                </Show>
              }
            >
              <div class="overflow-x-auto">
                <table class={tableClass}>
                  <thead>
                    <tr>
                      <Th class="w-10 pr-0">
                        <Checkbox
                          label={<span class="sr-only">{t("products.selectAll")}</span>}
                          checked={chosen().length === rows().length}
                          onChange={(on) =>
                            select(
                              rows().map((p) => p.id),
                              on,
                            )
                          }
                        />
                      </Th>
                      <Th>{t("products.colName")}</Th>
                      <Th class="hidden @2xl:table-cell">{t("products.colStatus")}</Th>
                      <Th class="hidden text-right @2xl:table-cell">{t("products.colPrice")}</Th>
                      <Th class="text-right">{t("products.colStock")}</Th>
                      <Th class="hidden text-right @3xl:table-cell">{t("products.colVariants")}</Th>
                    </tr>
                  </thead>
                  <tbody>
                    <For each={rows()}>
                      {(p) => (
                        <tr class="hover:bg-subtle">
                          <td class={`${tdClass} w-10 pr-0`}>
                            <Checkbox
                              label={
                                <span class="sr-only">
                                  {t("products.select", { name: productName(p.name) })}
                                </span>
                              }
                              checked={selected().has(p.id)}
                              onChange={(on) => select([p.id], on)}
                            />
                          </td>
                          <td class={`${tdClass} pl-2 @max-2xl:pr-0 @2xl:max-w-md`}>
                            <div class="flex items-center gap-2 @2xl:gap-3">
                              <ProductThumb image={p.image} />
                              <div class="min-w-0">
                                <A
                                  href={`/products/${p.id}`}
                                  class="line-clamp-2 font-semibold text-heading hover:text-accent-700 hover:underline"
                                >
                                  {productName(p.name)}
                                </A>
                                <div class="mt-1 flex flex-wrap items-center gap-x-1.5 gap-y-1 text-sm text-muted-foreground @2xl:hidden">
                                  <Badge tone={statusTone[p.status]}>
                                    {t(`status.${p.status}`)}
                                  </Badge>
                                  <span class="figures">{price(p)}</span>
                                </div>
                                <Show when={p.brand}>
                                  <span class="hidden text-sm text-muted-foreground @2xl:block">
                                    {p.brand}
                                  </span>
                                </Show>
                              </div>
                            </div>
                          </td>
                          <td class={`${tdClass} hidden @2xl:table-cell`}>
                            <Badge tone={statusTone[p.status]}>{t(`status.${p.status}`)}</Badge>
                          </td>
                          <td
                            class={`${tdClass} figures hidden text-right whitespace-nowrap @2xl:table-cell`}
                            classList={{ "text-muted-foreground": p.price_from == null }}
                          >
                            {price(p)}
                          </td>
                          <td class={`${tdClass} figures text-right`}>
                            <Stock product={p} />
                          </td>
                          <td class={`${tdClass} figures hidden text-right @3xl:table-cell`}>
                            {p.variant_count}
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
    </>
  );
}
