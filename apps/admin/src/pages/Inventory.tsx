import {
  Badge,
  Button,
  buttonClass,
  Card,
  Checkbox,
  Dialog,
  EmptyState,
  Icon,
  LoadingState,
  linkClass,
  listTableClass,
  Menu,
  SearchBox,
  showToast,
} from "@platform/ui";
import { A, useNavigate, useSearchParams } from "@solidjs/router";
import { createInfiniteQuery, createMutation, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { ProductThumb } from "../components/ProductThumb.tsx";
import { StockExport } from "../components/product/StockExport.tsx";
import { StockFilters } from "../components/product/StockFilters.tsx";
import { SelectAll } from "../components/Row.tsx";
import { createStockEdit, StockChangeRow, StockInput } from "../components/StockEdit.tsx";
import { errorMessage, formatDateTime, plural, productName, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { keepRowsOfSameShop, tenantKey, useMembership } from "../lib/me.ts";
import { levelFilter } from "../lib/product-filter.ts";
import { useSearchText } from "../lib/search-text.ts";
import { claims } from "../lib/session.ts";

type Row = Schemas["LevelRow"];

const variantName = (r: Row) => r.variant.map(productName).join(" / ");
const rowName = (r: Row) => [productName(r.name), variantName(r)].filter(Boolean).join(", ");

function Movements(props: { row: Row }) {
  const movements = createInfiniteQuery(() => ({
    queryKey: tenantKey("movements", props.row.variant_id),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/inventory/{variant_id}/movements", {
          params: {
            header: tenantHeader(),
            path: { variant_id: props.row.variant_id },
            query: { cursor: pageParam, limit: 50 },
          },
        }),
      ),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  }));
  const items = () => movements.data?.pages.flatMap((p) => p.items) ?? [];
  return (
    <QueryState query={movements}>
      {() => (
        <Show
          when={items().length > 0}
          fallback={<p class="text-sm text-muted-foreground">{t("inventory.noMovements")}</p>}
        >
          <div class="max-h-96 overflow-auto rounded-md border border-border">
            <table class={tableClass}>
              <thead>
                <tr>
                  <Th>{t("inventory.when")}</Th>
                  <Th>{t("inventory.kind")}</Th>
                  <Th class="text-right">{t("inventory.quantity")}</Th>
                  <Th class="text-right">{t("inventory.after")}</Th>
                </tr>
              </thead>
              <tbody>
                <For each={items()}>
                  {(m) => (
                    <tr>
                      <td class={`${tdClass} figures text-xs`}>{formatDateTime(m.created_at)}</td>
                      <td class={tdClass}>
                        {t(`inventory.kind_${m.kind}`)}
                        <span class="block text-xs text-muted-foreground">
                          {[m.note, m.actor === claims()?.sub ? t("audit.you") : undefined]
                            .filter(Boolean)
                            .join(" · ")}
                        </span>
                      </td>
                      <td class={`${tdClass} figures text-right`}>
                        {m.quantity > 0 ? `+${m.quantity}` : m.quantity}
                      </td>
                      <td class={`${tdClass} figures text-right`}>{m.on_hand_after}</td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </div>
          <Show when={movements.hasNextPage}>
            <Button
              class="mt-3"
              loading={movements.isFetchingNextPage}
              onClick={() => void movements.fetchNextPage()}
            >
              {t("common.loadMore")}
            </Button>
          </Show>
        </Show>
      )}
    </QueryState>
  );
}

export default function Inventory() {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const filter = createMemo(() => levelFilter(params));
  const { can } = useMembership();
  const { text, setText } = useSearchText();
  const [viewing, setViewing] = createSignal<Row | null>(null);
  const [selected, setSelected] = createSignal<ReadonlySet<string>>(new Set());
  const stock = createStockEdit();
  const levels = createInfiniteQuery(() => ({
    queryKey: tenantKey("inventory", filter()),
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/inventory", {
          params: {
            header: tenantHeader(),
            query: { ...filter(), cursor: pageParam, limit: 50 },
          },
        }),
      ),
    placeholderData: keepRowsOfSameShop,
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  }));
  const rows = () => levels.data?.pages.flatMap((p) => p.items) ?? [];
  const total = () => levels.data?.pages[0]?.total;
  const filtered = () => Object.keys(filter()).length > 0;
  const onlyLow = () =>
    Object.keys(filter()).join() === "state" && !filter().state?.includes("enough");
  createEffect(() => {
    tenantKey("inventory");
    filter();
    setSelected(new Set<string>());
  });
  const picked = () => rows().filter((r) => selected().has(r.variant_id));
  const select = (ids: string[], on: boolean) => {
    const next = new Set(picked().map((r) => r.variant_id));
    for (const id of ids) on ? next.add(id) : next.delete(id);
    setSelected(next);
  };
  const clear = () => {
    setText("");
    setParams({
      q: undefined,
      state: undefined,
      allow_backorder: undefined,
      product: undefined,
    });
  };

  const settings = createMutation(() => ({
    mutationFn: (v: { row: Row; track: boolean; allow_backorder: boolean }) =>
      unwrap(
        api.PUT("/admin/v1/inventory/{variant_id}", {
          params: { header: tenantHeader(), path: { variant_id: v.row.variant_id } },
          body: { track: v.track, allow_backorder: v.allow_backorder },
        }),
      ),
    onSuccess: async () => {
      void qc.invalidateQueries({ queryKey: tenantKey("products") });
      await qc.invalidateQueries({ queryKey: tenantKey("inventory") });
      showToast({ title: t("inventory.settingsSaved"), closeLabel: t("common.close") });
    },
    onError: (err) =>
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") }),
  }));

  const available = (r: Row) => (
    <Show
      when={r.track}
      fallback={<span class="font-normal text-muted-foreground">{t("inventory.untracked")}</span>}
    >
      <Show
        when={r.available > 0}
        fallback={<Badge tone="warning">{t("inventory.soldOut")}</Badge>}
      >
        {r.available}
      </Show>
    </Show>
  );

  return (
    <>
      <PageHeader title={t("inventory.title")} description={t("inventory.typeHint")} />
      <StockFilters
        filter={filter()}
        onChange={setParams}
        busy={levels.isPlaceholderData && t("common.loading")}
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
            <StockExport
              filter={filter()}
              total={total() ?? 0}
              selected={picked().map((r) => r.variant_id)}
            />
          </Show>
        }
        summary={
          <Show when={total() !== undefined}>
            <p role="status">{plural("products.variants", total() ?? 0)}</p>
          </Show>
        }
      />
      <Show when={filter().product_id}>
        <p class="mb-4 text-sm text-muted-foreground">
          {t("inventory.filtered", { name: rows()[0] ? productName(rows()[0]?.name ?? {}) : "…" })}{" "}
          <button type="button" class={linkClass} onClick={() => setParams({ product: undefined })}>
            {t("inventory.showAll")}
          </button>
        </p>
      </Show>
      <div inert={levels.isPlaceholderData}>
        <QueryState query={levels}>
          {() => (
            <Show
              when={rows().length > 0}
              fallback={
                <Show
                  when={filtered()}
                  fallback={
                    <EmptyState
                      icon="package"
                      title={t("inventory.emptyTitle")}
                      description={t("inventory.emptyDesc")}
                      action={
                        <A href="/products/new" class={buttonClass({ variant: "confirm" })}>
                          <Icon name="plus" />
                          {t("products.new")}
                        </A>
                      }
                    />
                  }
                >
                  <EmptyState
                    icon="search"
                    title={onlyLow() ? t("inventory.nothingLow") : t("products.noMatches")}
                    action={<Button onClick={clear}>{t("products.clearFilters")}</Button>}
                  />
                </Show>
              }
            >
              <Card
                padding="none"
                footer={
                  levels.hasNextPage ? (
                    <Button
                      loading={levels.isFetchingNextPage}
                      onClick={() => void levels.fetchNextPage()}
                    >
                      {t("common.loadMore")}
                    </Button>
                  ) : undefined
                }
              >
                <div class="@max-2xl:overflow-x-auto">
                  <table class={listTableClass}>
                    <thead>
                      <tr>
                        <Th class="hidden w-10 pr-0 @2xl:table-cell">
                          <SelectAll
                            label={t(
                              levels.hasNextPage ? "products.selectShown" : "products.selectAll",
                              { n: String(rows().length) },
                            )}
                            rows={rows().length}
                            chosen={picked().length}
                            onChange={(on) =>
                              select(
                                rows().map((r) => r.variant_id),
                                on,
                              )
                            }
                          />
                        </Th>
                        <Th>{t("inventory.product")}</Th>
                        <Th class="hidden text-right @2xl:table-cell">{t("inventory.reserved")}</Th>
                        <Th class="hidden text-right @2xl:table-cell">
                          {t("inventory.available")}
                        </Th>
                        <Th class="text-right">{t("inventory.onHand")}</Th>
                        <Th srOnly>{t("common.actions")}</Th>
                      </tr>
                    </thead>
                    <tbody>
                      <For each={rows()}>
                        {(r) => (
                          <>
                            <tr class="hover:bg-subtle">
                              <td class={`${tdClass} hidden w-10 pr-0 @2xl:table-cell`}>
                                <Checkbox
                                  label={
                                    <span class="sr-only">
                                      {t("products.select", { name: rowName(r) })}
                                    </span>
                                  }
                                  checked={selected().has(r.variant_id)}
                                  onChange={(on) => select([r.variant_id], on)}
                                />
                              </td>
                              <th scope="row" class={`${tdClass} text-left font-normal @2xl:pl-2`}>
                                <div class="flex items-center gap-3">
                                  <ProductThumb image={r.image} />
                                  <div class="min-w-0">
                                    <A
                                      href={`/products/${r.product_id}`}
                                      class="line-clamp-2 font-semibold text-heading hover:text-accent-700 hover:underline"
                                    >
                                      {productName(r.name)}
                                    </A>
                                    <span class="block text-sm text-muted-foreground">
                                      <Show when={variantName(r)}>
                                        {variantName(r)}
                                        <span class="hidden @2xl:inline"> · </span>
                                      </Show>
                                      <span class="block font-mono text-xs @2xl:inline">
                                        {r.sku}
                                      </span>
                                    </span>
                                    <Show when={r.allow_backorder}>
                                      <span class="block text-sm text-muted-foreground">
                                        {t("inventory.backorderOn")}
                                      </span>
                                    </Show>
                                    <Show when={r.track}>
                                      <span class="figures mt-1 flex flex-wrap items-center gap-x-2 text-sm text-muted-foreground @2xl:hidden">
                                        <Show
                                          when={r.available > 0}
                                          fallback={
                                            <Badge tone="warning">{t("inventory.soldOut")}</Badge>
                                          }
                                        >
                                          <span>
                                            {t("inventory.availableShort", {
                                              n: String(r.available),
                                            })}
                                          </span>
                                        </Show>
                                        <Show when={r.reserved > 0}>
                                          <span>
                                            {t("inventory.reservedShort", {
                                              n: String(r.reserved),
                                            })}
                                          </span>
                                        </Show>
                                      </span>
                                    </Show>
                                  </div>
                                </div>
                              </th>
                              <td class={`${tdClass} figures hidden text-right @2xl:table-cell`}>
                                {r.reserved}
                              </td>
                              <td
                                class={`${tdClass} figures hidden text-right font-semibold @2xl:table-cell`}
                              >
                                {available(r)}
                              </td>
                              <td class={`${tdClass} text-right`}>
                                <StockInput stock={stock} level={r} name={rowName(r)} />
                              </td>
                              <td class={`${tdClass} w-10 pl-0 text-right`}>
                                <Menu
                                  triggerLabel={`${t("common.actions")}: ${rowName(r)}`}
                                  trigger={<Icon name="ellipsis_v" />}
                                  triggerClass={buttonClass({
                                    category: "tertiary",
                                    size: "small",
                                    iconOnly: true,
                                  })}
                                  items={[
                                    {
                                      label: t("inventory.movements"),
                                      icon: "history",
                                      onSelect: () => setViewing(r),
                                    },
                                    {
                                      label: t("inventory.openProduct"),
                                      icon: "package",
                                      onSelect: () => navigate(`/products/${r.product_id}`),
                                    },
                                    {
                                      label: r.track
                                        ? t("inventory.trackOff")
                                        : t("inventory.trackOn"),
                                      separatorBefore: true,
                                      onSelect: () =>
                                        settings.mutate({
                                          row: r,
                                          track: !r.track,
                                          allow_backorder: r.allow_backorder,
                                        }),
                                    },
                                    {
                                      label: r.allow_backorder
                                        ? t("inventory.backorderDisable")
                                        : t("inventory.backorderEnable"),
                                      onSelect: () =>
                                        settings.mutate({
                                          row: r,
                                          track: r.track,
                                          allow_backorder: !r.allow_backorder,
                                        }),
                                    },
                                  ]}
                                />
                              </td>
                            </tr>
                            <StockChangeRow stock={stock} level={r} name={rowName(r)} columns={6} />
                          </>
                        )}
                      </For>
                    </tbody>
                  </table>
                </div>
              </Card>
            </Show>
          )}
        </QueryState>
      </div>

      <Dialog
        open={viewing() !== null}
        onOpenChange={(o) => !o && setViewing(null)}
        title={t("inventory.movementsTitle", {
          name: (() => {
            const r = viewing();
            return r ? rowName(r) : "";
          })(),
        })}
        closeLabel={t("common.close")}
      >
        <Show when={viewing()} fallback={<LoadingState label={t("common.loading")} />}>
          {(r) => <Movements row={r()} />}
        </Show>
      </Dialog>
    </>
  );
}
