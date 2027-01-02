import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Card,
  Checkbox,
  Dialog,
  EmptyState,
  Icon,
  listTableClass,
  SearchBox,
  showToast,
  Tabs,
  type Tone,
} from "@platform/ui";
import { A, useSearchParams } from "@solidjs/router";
import { createInfiniteQuery, createMutation, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState, Th, tdClass } from "../components/Page.tsx";
import { ErrorText } from "../components/Plan.tsx";
import { ProductThumb } from "../components/ProductThumb.tsx";
import { ProductExportMenu } from "../components/product/ProductExportMenu.tsx";
import { ProductFilters } from "../components/product/ProductFilters.tsx";
import { ProductStock } from "../components/product/ProductStock.tsx";
import { SelectAll } from "../components/Row.tsx";
import { SizeGuideSelect } from "../components/SizeGuideSelect.tsx";
import { errorMessage, locale, plural, productName, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { keepRowsOfSameShop, tenantKey, useMembership } from "../lib/me.ts";
import { formatMoney } from "../lib/money.ts";
import { refusalOf } from "../lib/plan.ts";
import {
  PRODUCT_VIEWS,
  productFilter,
  productParams,
  productView,
  productViewParams,
} from "../lib/product-filter.ts";
import { useMarkets, useTodo } from "../lib/queries.ts";
import { useSearchText } from "../lib/search-text.ts";

type Status = Schemas["ProductStatus"];
type Product = Schemas["ProductSummary"];
type BulkChange = { status: Status } | { size_guide_id: string | null };

export const statusTone: Record<Status, Tone> = {
  draft: "neutral",
  active: "success",
  archived: "neutral",
};

const API_MAX_IDS = 100;

function price(p: Product): string {
  if (p.price_from == null || !p.currency) return t("prices.notSold");
  const amount = formatMoney(p.price_from, p.currency, locale());
  if (p.price_varies) return t("products.priceFrom", { price: amount });
  return amount;
}

const regularPrice = (p: Product) =>
  p.regular_from != null &&
  p.currency &&
  t("products.regularPrice", { price: formatMoney(p.regular_from, p.currency, locale()) });

const secondLine = (p: Product) =>
  p.variant_count === 1 ? p.default_sku : plural("products.variants", p.variant_count);

export default function Products() {
  const qc = useQueryClient();
  const [params, setParams] = useSearchParams();
  const { text, setText } = useSearchText();
  const { can } = useMembership();
  const [selected, setSelected] = createSignal<ReadonlySet<string>>(new Set());
  const [choosingGuide, setChoosingGuide] = createSignal(false);
  const [guide, setGuide] = createSignal("");
  const [refused, setRefused] = createSignal<{ name: string; reason: unknown }[]>([]);
  const overPlan = () => refused().find((r) => refusalOf(r.reason))?.reason;
  const markets = useMarkets();
  const todo = useTodo();
  const filter = createMemo(() => productFilter(params));
  const view = () => productView(filter());
  const pricedMarket = () => {
    const all = markets.data?.items ?? [];
    const shown = filter().market_id;
    return shown || new Set(all.map((m) => m.currency)).size > 1
      ? all.find((m) => (shown ? m.id === shown : m.is_default))?.name
      : undefined;
  };

  const products = createInfiniteQuery(() => ({
    queryKey: tenantKey("products", filter()),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/products", {
          params: {
            header: tenantHeader(),
            query: { ...filter(), limit: 50, cursor: pageParam },
          },
        }),
      ),
    placeholderData: keepRowsOfSameShop,
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  }));

  const rows = () => products.data?.pages.flatMap((p) => p.items) ?? [];
  const total = () => products.data?.pages[0]?.total;
  const ownFilters = () =>
    Object.keys(filter()).filter((key) => view() === "all" || !(key in productViewParams(view())));
  createEffect(() => {
    tenantKey("products");
    filter();
    setSelected(new Set<string>());
  });
  const clear = () => {
    setText("");
    const off = ownFilters().map((key) => [key, undefined]);
    setParams(productParams(Object.fromEntries(off)));
  };
  const selectedRows = () => rows().filter((p) => selected().has(p.id));
  const select = (ids: string[], on: boolean) => {
    const next = new Set(selectedRows().map((p) => p.id));
    for (const id of ids) on ? next.add(id) : next.delete(id);
    setSelected(next);
  };

  const bulk = createMutation(() => ({
    mutationFn: async ({ items, ...to }: BulkChange & { items: Product[] }) => {
      const results: Schemas["ProductStatusItem"][] = [];
      for (let i = 0; i < items.length; i += API_MAX_IDS) {
        const ids = items.slice(i, i + API_MAX_IDS).map((p) => p.id);
        const params = { header: tenantHeader() };
        const answer = await unwrap(
          "status" in to
            ? api.POST("/admin/v1/products/status", { params, body: { ids, ...to } })
            : api.POST("/admin/v1/products/size-guide", { params, body: { ids, ...to } }),
        );
        results.push(...answer.items);
      }
      return results;
    },
    onSuccess: (results, { items, ...to }) => {
      const failed = results.flatMap((r) => (r.error ? [{ id: r.id, error: r.error }] : []));
      setRefused(
        failed.map(({ id, error }) => {
          const p = items.find((x) => x.id === id);
          return {
            name: p ? productName(p.name) : id,
            reason:
              "status" in to && to.status === "active" && p?.variant_count === 0
                ? t("products.needsVariant")
                : new ApiError(error.status, error.code, undefined, undefined, error.plan),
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
  const change = (to: BulkChange) => {
    setRefused([]);
    bulk.mutate({ ...to, items: selectedRows() });
  };
  const statusButton = (status: Status, label: string) => (
    <Button
      loading={bulk.isPending && "status" in bulk.variables && bulk.variables.status === status}
      disabled={bulk.isPending}
      onClick={() => change({ status })}
    >
      {label}
    </Button>
  );

  const list = (
    <>
      <ProductFilters
        filter={filter()}
        inView={view() !== "all"}
        onChange={(change) => setParams(productParams(change))}
        busy={products.isPlaceholderData && t("common.loading")}
        search={
          <SearchBox
            label={t("products.search")}
            placeholder={t("products.search")}
            clearLabel={t("common.clearSearch")}
            value={text()}
            onChange={setText}
          />
        }
        actions={
          <Show when={can("admin")}>
            <ProductExportMenu
              filter={filter()}
              total={total() ?? 0}
              selected={selectedRows().map((p) => p.id)}
            />
          </Show>
        }
        summary={
          <Show when={total() !== undefined}>
            <p role="status">{plural("products.count", total() ?? 0)}</p>
            <Show when={pricedMarket()}>
              {(market) => <p>· {t("products.pricesIn", { market: market() })}</p>}
            </Show>
          </Show>
        }
      />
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
                  {r.name}
                  <Show when={!refusalOf(r.reason)}>
                    : <ErrorText error={r.reason} />
                  </Show>
                </li>
              )}
            </For>
          </ul>
          <Show when={overPlan()}>
            {(reason) => (
              <p class="pt-2">
                <ErrorText error={reason()} />
              </p>
            )}
          </Show>
        </Alert>
      </Show>
      <QueryState query={products}>
        {() => (
          <Show
            when={rows().length > 0}
            fallback={
              <Show
                when={ownFilters().length > 0}
                fallback={
                  <EmptyState
                    icon={view() === "all" ? "package" : "check-circle"}
                    title={t(`products.none.${view()}`)}
                    description={t(`products.noneDesc.${view()}`)}
                    action={
                      <Show when={view() === "all"}>
                        <A href="/products/new" class={buttonClass({ variant: "confirm" })}>
                          <Icon name="plus" />
                          {t("products.new")}
                        </A>
                      </Show>
                    }
                  />
                }
              >
                <EmptyState
                  icon="search"
                  title={t("products.noMatches")}
                  action={<Button onClick={clear}>{t("products.clearFilters")}</Button>}
                />
              </Show>
            }
          >
            <div inert={products.isPlaceholderData}>
              <Card
                padding="none"
                footer={
                  products.hasNextPage ? (
                    <>
                      <p class="mr-2 text-sm text-muted-foreground">
                        {t("products.shown", { n: String(rows().length) })}
                      </p>
                      <Button
                        loading={products.isFetchingNextPage}
                        onClick={() => void products.fetchNextPage()}
                      >
                        {t("common.loadMore")}
                      </Button>
                    </>
                  ) : undefined
                }
              >
                <div class="@max-2xl:overflow-x-auto">
                  <table class={listTableClass}>
                    <thead>
                      <tr>
                        <Th class="w-10 pr-0">
                          <SelectAll
                            label={t(
                              products.hasNextPage ? "products.selectShown" : "products.selectAll",
                              { n: String(rows().length) },
                            )}
                            rows={rows().length}
                            chosen={selectedRows().length}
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
                        <Th class="hidden text-right @2xl:table-cell">{t("prices.current")}</Th>
                        <Th class="text-right">{t("products.colStock")}</Th>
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
                                  <div class="flex flex-wrap items-center gap-x-1.5 text-muted-foreground">
                                    <span
                                      classList={{
                                        "font-mono text-xs": p.variant_count === 1,
                                        "text-sm": p.variant_count !== 1,
                                      }}
                                    >
                                      {secondLine(p)}
                                    </span>
                                    <span class="@2xl:hidden">
                                      <Badge tone={statusTone[p.status]}>
                                        {t(`status.${p.status}`)}
                                      </Badge>
                                    </span>
                                  </div>
                                  <span class="figures mt-1 block text-sm text-muted-foreground @2xl:hidden">
                                    {p.regular_from == null
                                      ? price(p)
                                      : t("products.priceNow", { price: price(p) })}
                                    <Show when={regularPrice(p)}>
                                      {(text) => <span class="block text-xs">{text()}</span>}
                                    </Show>
                                  </span>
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
                              <Show when={regularPrice(p)}>
                                {(text) => (
                                  <span class="block text-xs text-muted-foreground">{text()}</span>
                                )}
                              </Show>
                            </td>
                            <td class={`${tdClass} figures text-right`}>
                              <ProductStock product={p} />
                            </td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </div>
              </Card>
            </div>
            <Show when={selectedRows().length > 0}>
              <section
                aria-label={t("products.selection")}
                class="sticky bottom-[calc(var(--bottom-bar)+0.75rem)] z-20 mt-4 flex flex-wrap items-center gap-2 rounded-lg border border-border-strong bg-card p-3 shadow-overlay"
              >
                <p class="mr-auto text-sm font-semibold text-heading" aria-live="polite">
                  {t("products.selected", { n: String(selectedRows().length) })}
                </p>
                {statusButton("active", t("products.activate"))}
                {statusButton("draft", t("products.toDraft"))}
                {statusButton("archived", t("products.archive"))}
                <Button
                  disabled={bulk.isPending}
                  onClick={() => {
                    setGuide("");
                    setChoosingGuide(true);
                  }}
                >
                  {t("sizeGuide.label")}
                </Button>
                <Button category="tertiary" onClick={() => setSelected(new Set())}>
                  {t("products.clearSelection")}
                </Button>
              </section>
            </Show>
          </Show>
        )}
      </QueryState>
    </>
  );
  const tabs = PRODUCT_VIEWS.map((value) => ({
    value,
    get label() {
      return t(`products.views.${value}`);
    },
    get count() {
      return value === "low" ? todo.data?.products_to_restock || undefined : undefined;
    },
    content: () => list,
  }));

  return (
    <>
      <PageHeader
        title={t("products.title")}
        actions={
          <A href="/products/new" class={buttonClass({ variant: "confirm" })}>
            <Icon name="plus" />
            {t("products.new")}
          </A>
        }
      />
      <Dialog
        open={choosingGuide()}
        onOpenChange={setChoosingGuide}
        size="sm"
        title={t("sizeGuide.label")}
        description={t("products.selected", { n: String(selectedRows().length) })}
        footer={
          <>
            <Button onClick={() => setChoosingGuide(false)}>{t("common.cancel")}</Button>
            <Button
              variant="confirm"
              onClick={() => {
                setChoosingGuide(false);
                change({ size_guide_id: guide() || null });
              }}
            >
              {t("common.save")}
            </Button>
          </>
        }
      >
        <SizeGuideSelect
          value={guide()}
          onChange={setGuide}
          none={t("sizeGuide.byCategory")}
          noneHint={t("sizeGuide.bulkHint")}
        />
      </Dialog>
      <Tabs
        label={t("products.views.label")}
        value={view()}
        onChange={(value) => {
          const next = PRODUCT_VIEWS.find((v) => v === value);
          if (next) setParams(productViewParams(next));
        }}
        items={tabs}
      />
    </>
  );
}
