import {
  Badge,
  Button,
  Collapse,
  controlClass,
  FormGroup,
  Icon,
  linkClass,
  showToast,
  TextField,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createSignal, createUniqueId, For, type JSX, Show } from "solid-js";
import { errorMessage, formatDateTime, locale, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { formatMoney, fromLocalInput, minorToInput, toLocalInput } from "../lib/money.ts";
import {
  type PriceFields,
  type PriceRefusal,
  priceKey,
  type TypedPrices,
  typedFields,
} from "../lib/prices.ts";
import { usePriceLists } from "../lib/queries.ts";
import { QueryState, Th, tableClass, tdClass } from "./Page.tsx";
import {
  StockChange,
  StockChangeRow,
  type StockEdit,
  StockInput,
  stackedCell,
  stockNews,
} from "./StockEdit.tsx";

type PriceList = Schemas["PriceList"];
type History = Schemas["VariantPriceHistory"];

export interface PricedVariant {
  id: string;
  sku: string;
  label: string;
  /** No longer in the form: it goes with the next save and cannot be edited. */
  removed: boolean;
}

export function priceListLabel(list: PriceList, lists: readonly PriceList[]): string {
  return lists.filter((l) => l.currency === list.currency).length > 1 ? list.name : list.currency;
}

export function useProductStock(productId: () => string) {
  return createQuery(() => ({
    queryKey: tenantKey("inventory", "product", productId()),
    queryFn: async () => {
      const header = tenantHeader();
      const items: Schemas["LevelRow"][] = [];
      let cursor: string | undefined;
      do {
        const page = await unwrap(
          api.GET("/admin/v1/inventory", {
            params: { header, query: { product_id: productId(), limit: 100, cursor } },
          }),
        );
        items.push(...page.items);
        cursor = page.next_cursor ?? undefined;
      } while (cursor);
      return items;
    },
  }));
}

export function priceHistoryQuery(productId: string, at?: string) {
  return {
    queryKey: tenantKey("price-history", productId, at ?? ""),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/products/{id}/price-history", {
          params: { header: tenantHeader(), path: { id: productId }, query: { at } },
        }),
      ),
  };
}

function VariantName(props: { variant: PricedVariant }) {
  return (
    <>
      {props.variant.label}
      <Show when={props.variant.sku !== props.variant.label}>
        <span class="hidden font-mono text-xs font-normal text-muted-foreground @lg:block">
          {props.variant.sku}
        </span>
      </Show>
    </>
  );
}

function PriceHistory(props: { list: PriceList; label: string; entry: History | undefined }) {
  return (
    <Collapse
      summary={
        <span>
          {`${t("prices.history")}: ${props.label}`}{" "}
          <span class="sr-only">({props.list.name})</span>
        </span>
      }
    >
      <Show
        when={(props.entry?.intervals.length ?? 0) > 0}
        fallback={<p class="pb-2 text-sm text-muted-foreground">{t("prices.noHistory")}</p>}
      >
        <div class="mb-2 max-w-2xl overflow-x-auto rounded-md border border-border">
          <table class={tableClass}>
            <thead>
              <tr>
                <Th class="@max-lg:px-2!">{t("prices.from")}</Th>
                <Th class="@max-lg:px-2">{t("prices.to")}</Th>
                <Th class="text-right @max-lg:px-2">{t("prices.amount")}</Th>
                <Th class="@max-lg:px-2!">{t("prices.cause")}</Th>
              </tr>
            </thead>
            <tbody>
              <For each={props.entry?.intervals ?? []}>
                {(i) => (
                  <tr>
                    <td class={`${tdClass} figures text-xs @max-lg:px-2!`}>
                      {formatDateTime(i.valid_from)}
                    </td>
                    <td class={`${tdClass} figures text-xs @max-lg:px-2`}>
                      {i.valid_to ? formatDateTime(i.valid_to) : t("prices.now")}
                    </td>
                    <td class={`${tdClass} figures text-right @max-lg:px-2 @max-lg:text-xs`}>
                      {formatMoney(i.amount_minor, props.list.currency, locale())}
                    </td>
                    <td class={`${tdClass} @max-lg:px-2!`}>{t(`prices.cause_${i.cause}`)}</td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </div>
      </Show>
    </Collapse>
  );
}

interface PricesProps {
  productId: string;
  variants: PricedVariant[];
  typed: TypedPrices;
  setTyped: (key: string, fields: Partial<PriceFields> | undefined) => void;
  stock: StockEdit;
  detailsOpen: boolean;
  onDetails: (open: boolean) => void;
  refused: PriceRefusal[];
  narrow: boolean;
  details: (variant: string) => JSX.Element;
  mustOpen: (variant: string) => boolean;
}

export const priceFieldId = (list: string, variant: string, field: keyof PriceFields) =>
  `${priceKey(list, variant)}/${field}`;

function PriceTable(props: PricesProps & { lists: PriceList[] }) {
  const qc = useQueryClient();
  const [asOf, setAsOf] = createSignal("");
  const asOfId = createUniqueId();
  const today = createQuery(() => priceHistoryQuery(props.productId));
  const onDate = createQuery(() => ({
    ...priceHistoryQuery(props.productId, fromLocalInput(asOf()) ?? undefined),
    placeholderData: (previous: Schemas["PriceHistory"] | undefined) => previous,
  }));
  const levels = useProductStock(() => props.productId);
  const level = (variantId: string) => levels.data?.find((l) => l.variant_id === variantId);

  const label = (list: PriceList) => priceListLabel(list, props.lists);
  const money = (list: PriceList, minor: number) => formatMoney(minor, list.currency, locale());
  const find = (history: Schemas["PriceHistory"] | undefined, list: PriceList, id: string) =>
    history?.items.find((h) => h.variant_id === id && h.price_list_id === list.id);
  const entry = (list: PriceList, variantId: string) => find(today.data, list, variantId);
  const row = (list: PriceList, variant: PricedVariant): PriceFields => {
    const p = entry(list, variant.id)?.price;
    return {
      price: minorToInput(p?.amount_minor),
      compareAt: minorToInput(p?.compare_at_minor),
      ...(variant.removed ? {} : props.typed[priceKey(list.id, variant.id)]),
    };
  };
  const field = (list: PriceList, variant: PricedVariant, name: keyof PriceFields) => {
    const wrong = () =>
      props.refused.find((r) => r.list === list.id && r.variant === variant.id && r.field === name)
        ?.message;
    return (
      <TextField
        class={name === "compareAt" ? undefined : wrong() ? "w-28" : "w-21 @lg:w-28"}
        hideLabel
        label={`${t(`prices.${name}`, { currency: label(list) })}: ${variant.label}`}
        placeholder={name === "price" ? t("prices.noPrice") : undefined}
        value={row(list, variant)[name]}
        disabled={variant.removed}
        onChange={(text) => props.setTyped(priceKey(list.id, variant.id), { [name]: text })}
        inputMode="decimal"
        inputClass="figures text-right @max-lg:px-2"
        error={wrong()}
        ref={(input) => {
          input.dataset.price = priceFieldId(list.id, variant.id, name);
        }}
      />
    );
  };
  const refresh = async () => {
    void qc.invalidateQueries({ queryKey: tenantKey("products") });
    await qc.invalidateQueries({ queryKey: tenantKey("price-history", props.productId) });
  };

  const stop = createMutation(() => ({
    mutationFn: ({ list, variant }: { list: PriceList; variant: PricedVariant }) =>
      unwrap(
        api.DELETE("/admin/v1/price-lists/{id}/prices/{variant_id}", {
          params: { header: tenantHeader(), path: { id: list.id, variant_id: variant.id } },
        }),
      ),
    onSuccess: async (_, { list, variant }) => {
      props.setTyped(priceKey(list.id, variant.id), undefined);
      await refresh();
    },
    onError: (err) =>
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") }),
  }));

  const claims = (h: History | undefined) =>
    h?.omnibus.on_sale && h.omnibus.claim && h.omnibus.discount_percent != null;
  const onSale = (list: PriceList, h: History | undefined) => (
    <Show when={h?.omnibus.on_sale}>
      <div class="grid gap-0.5 text-xs">
        <p class="flex flex-wrap items-center gap-x-1.5 gap-y-1">
          <Badge tone="info">{t("prices.onSale")}</Badge>
          <span class="figures font-semibold text-heading">
            {t("prices.priceNow", { price: money(list, h?.omnibus.current_minor ?? 0) })}
          </span>
        </p>
        <Show when={claims(h)}>
          {/* A percentage may only be advertised when the Omnibus claim holds. */}
          <p class="figures text-muted-foreground">
            {t("prices.percentOf", {
              percent: String(h?.omnibus.discount_percent),
              price: lowest(list, h),
            })}
          </p>
        </Show>
      </div>
    </Show>
  );
  const lowest = (list: PriceList, h: History | undefined) =>
    h?.omnibus.reference_minor != null ? money(list, h.omnibus.reference_minor) : "—";
  const [opened, setOpened] = createSignal<ReadonlySet<string>>(new Set());
  const unsaved = (id: string) =>
    props.stock.typed[id] !== undefined ||
    props.refused.some((r) => r.variant === id) ||
    props.lists.some(
      (l) =>
        typedFields(props.typed[priceKey(l.id, id)], entry(l, id)?.price ?? undefined).length > 0,
    );
  const open = (id: string) =>
    props.variants.length === 1 || opened().has(id) || unsaved(id) || props.mustOpen(id);
  const toggle = (id: string) => {
    const next = new Set(opened());
    if (unsaved(id) || !next.delete(id)) next.add(id);
    setOpened(next);
  };
  const stockText = (l: Schemas["LevelRow"]) =>
    [
      `${t("inventory.onHand")}: ${l.on_hand}`,
      l.track && t("inventory.availableShort", { n: String(l.available) }),
      l.track && l.reserved > 0 && t("inventory.reservedShort", { n: String(l.reserved) }),
    ]
      .filter(Boolean)
      .join(", ");
  const summary = (id: string) => {
    const l = level(id);
    return [
      ...props.lists.flatMap((list) => {
        const h = entry(list, id);
        if (!h?.price) return [];
        const regular = money(list, h.price.amount_minor);
        const now = h.omnibus.on_sale ? money(list, h.omnibus.current_minor ?? 0) : undefined;
        return [now ? `${regular} · ${t("prices.priceNow", { price: now })}` : regular];
      }),
      ...(l ? [stockText(l)] : []),
    ];
  };
  const current = (list: PriceList, h: History | undefined) =>
    h?.omnibus.current_minor != null ? money(list, h.omnibus.current_minor) : t("prices.notSold");

  return (
    <Show when={today.data} fallback={<QueryState query={today}>{() => null}</QueryState>}>
      <div class="@container flex flex-col gap-4">
        <div class="overflow-x-auto rounded-md border border-border">
          <table class={`${tableClass} block @lg:table`}>
            <thead class="hidden @lg:table-header-group">
              <tr>
                <Th>{t("editor.variant")}</Th>
                <Show when={props.lists.length > 0}>
                  <Th>{t("prices.priceWithTax")}</Th>
                </Show>
                <Th class="text-right">{t("inventory.onHand")}</Th>
              </tr>
            </thead>
            <tbody class="block @lg:table-row-group">
              <For each={props.variants}>
                {(v) => (
                  <>
                    <tr class="block @lg:table-row">
                      <th
                        scope="row"
                        class={`${stackedCell} block text-left font-semibold text-heading`}
                      >
                        <Show when={props.variants.length > 1}>
                          <button
                            type="button"
                            class="flex w-full items-start gap-1.5 rounded-sm text-left @lg:hidden"
                            aria-expanded={open(v.id)}
                            onClick={() => toggle(v.id)}
                          >
                            <Icon
                              name={open(v.id) ? "chevron-down" : "chevron-right"}
                              class="mt-0.5 shrink-0 text-muted-foreground"
                            />
                            <span class="min-w-0">
                              {v.label}
                              <For each={summary(v.id)}>
                                {(line) => (
                                  <span class="figures block text-xs font-normal text-muted-foreground">
                                    {line}
                                  </span>
                                )}
                              </For>
                            </span>
                          </button>
                        </Show>
                        <div classList={{ "hidden @lg:block": props.variants.length > 1 }}>
                          <VariantName variant={v} />
                        </div>
                        <Show when={v.removed}>
                          <span class="block text-xs font-normal text-error-700">
                            {t("editor.goesOnSave")}
                          </span>
                        </Show>
                      </th>
                      <Show when={props.lists.length > 0}>
                        <td class={`${stackedCell} ${open(v.id) ? "block" : "hidden"}`}>
                          <p class="mb-1 text-sm font-semibold text-heading @lg:hidden">
                            {t("prices.priceWithTax")}
                          </p>
                          <div class="flex flex-wrap gap-x-6 gap-y-2">
                            <For each={props.lists}>
                              {(list) => (
                                <div class="flex max-w-full flex-wrap items-center gap-x-2 gap-y-1">
                                  <div class="flex flex-wrap items-center gap-x-1.5">
                                    {field(list, v, "price")}
                                    <span
                                      aria-hidden="true"
                                      class="min-w-0 text-xs wrap-anywhere text-muted-foreground"
                                    >
                                      {label(list)}
                                    </span>
                                  </div>
                                  {onSale(list, entry(list, v.id))}
                                </div>
                              )}
                            </For>
                          </div>
                        </td>
                      </Show>
                      <td
                        class={`${stackedCell} items-center justify-between gap-3 text-right ${open(v.id) ? "flex" : "hidden"}`}
                      >
                        <span
                          aria-hidden="true"
                          class="text-sm font-semibold text-heading @lg:hidden"
                        >
                          {t("inventory.onHand")}
                        </span>
                        <Show when={level(v.id)} fallback="…">
                          {(l) => (
                            <div>
                              <Show when={!v.removed} fallback={l().on_hand}>
                                <StockInput stock={props.stock} level={l()} name={v.label} />
                              </Show>
                              <Show when={l().track && l().reserved > 0}>
                                <span class="block text-xs text-muted-foreground">
                                  {t("inventory.reservedShort", { n: String(l().reserved) })}
                                </span>
                              </Show>
                            </div>
                          )}
                        </Show>
                      </td>
                      <Show when={props.narrow && !v.removed && open(v.id)}>
                        <Show when={level(v.id)}>
                          {(l) => (
                            <Show when={stockNews(props.stock, l())}>
                              <td class="block bg-subtle px-3 py-2">
                                <StockChange stock={props.stock} level={l()} name={v.label} />
                              </td>
                            </Show>
                          )}
                        </Show>
                        <td class="block px-3 py-2">{props.details(v.id)}</td>
                      </Show>
                    </tr>
                    <Show when={!props.narrow && !v.removed && level(v.id)}>
                      {(l) => (
                        <StockChangeRow
                          stock={props.stock}
                          level={l()}
                          name={v.label}
                          columns={props.lists.length > 0 ? 3 : 2}
                        />
                      )}
                    </Show>
                  </>
                )}
              </For>
            </tbody>
          </table>
        </div>
        <p class="text-sm text-muted-foreground">
          {t("inventory.typeHint")}{" "}
          <A href={`/inventory?product=${props.productId}`} class={linkClass}>
            {t("inventory.openInventory")}
          </A>
        </p>
        <Show when={props.lists.length > 0}>
          <Collapse
            class="border-t border-border pt-2"
            summary={t("prices.details")}
            open={props.detailsOpen}
            onToggle={props.onDetails}
          >
            <div class="-ml-5 flex flex-col gap-6">
              <p class="text-sm text-muted-foreground">{t("prices.lead")}</p>
              <For each={props.lists}>
                {(list) => (
                  <section aria-labelledby={`pl-${list.id}`} class="flex flex-col gap-3">
                    <h3 id={`pl-${list.id}`} class="text-sm font-semibold text-heading">
                      {list.name}
                    </h3>
                    <div class="overflow-x-auto rounded-md border border-border">
                      <table class={tableClass}>
                        <thead>
                          <tr>
                            <Th class="@max-lg:px-2!">{t("editor.variant")}</Th>
                            <Th class="@max-lg:px-2">
                              {t("prices.compareAt", { currency: label(list) })}
                            </Th>
                            <Th class="hidden text-right @xl:table-cell">{t("prices.current")}</Th>
                            <Th class="hidden text-right @xl:table-cell">{t("prices.omnibus")}</Th>
                            <Th srOnly>{t("common.actions")}</Th>
                          </tr>
                        </thead>
                        <tbody>
                          <For each={props.variants}>
                            {(v) => {
                              const h = () => find(onDate.data, list, v.id);
                              return (
                                <tr>
                                  <th
                                    scope="row"
                                    class={`${tdClass} text-left font-semibold text-heading @max-lg:px-2!`}
                                  >
                                    {v.label}
                                    <span class="figures block text-xs font-normal text-muted-foreground @xl:hidden">
                                      {t("prices.current")}: {current(list, h())}
                                      <br />
                                      {t("prices.omnibus")}: {lowest(list, h())}
                                    </span>
                                  </th>
                                  <td class={`${tdClass} w-28 @max-lg:px-2`}>
                                    {field(list, v, "compareAt")}
                                  </td>
                                  <td class={`${tdClass} figures hidden text-right @xl:table-cell`}>
                                    {current(list, h())}
                                  </td>
                                  <td class={`${tdClass} figures hidden text-right @xl:table-cell`}>
                                    {lowest(list, h())}
                                  </td>
                                  <td class={`${tdClass} text-right @max-lg:px-2!`}>
                                    <Show when={!v.removed && entry(list, v.id)?.price}>
                                      <Button
                                        category="tertiary"
                                        size="small"
                                        class="@max-lg:whitespace-normal"
                                        loading={
                                          stop.isPending &&
                                          stop.variables?.list.id === list.id &&
                                          stop.variables.variant.id === v.id
                                        }
                                        onClick={() => stop.mutate({ list, variant: v })}
                                      >
                                        {t("prices.stop")}
                                        <span class="sr-only">
                                          : {v.label} ({list.name})
                                        </span>
                                      </Button>
                                    </Show>
                                  </td>
                                </tr>
                              );
                            }}
                          </For>
                        </tbody>
                      </table>
                    </div>
                    <div class="flex flex-col">
                      <For each={props.variants}>
                        {(v) => (
                          <PriceHistory
                            list={list}
                            label={v.label}
                            entry={find(onDate.data, list, v.id)}
                          />
                        )}
                      </For>
                    </div>
                  </section>
                )}
              </For>
              <FormGroup
                class="w-64 max-w-full"
                label={t("prices.asOf")}
                description={t("prices.asOfHint")}
                for={asOfId}
              >
                <input
                  id={asOfId}
                  type="datetime-local"
                  aria-describedby={`${asOfId}-desc`}
                  class={`${controlClass} figures`}
                  value={asOf()}
                  max={toLocalInput(new Date(Date.now() + 365 * 86_400_000).toISOString())}
                  onChange={(e) => setAsOf(e.currentTarget.value)}
                />
              </FormGroup>
            </div>
          </Collapse>
        </Show>
      </div>
    </Show>
  );
}

export function ProductPrices(props: PricesProps) {
  const lists = usePriceLists();
  return (
    <QueryState query={lists}>
      {(data) => (
        <>
          <Show when={data.items.length === 0}>
            <NoPriceLists />
          </Show>
          <PriceTable {...props} lists={data.items} />
        </>
      )}
    </QueryState>
  );
}

export function NoPriceLists(props: { canWait?: boolean }) {
  return (
    <p class="text-sm text-muted-foreground">
      {t("prices.noLists")} <Show when={props.canWait}>{t("prices.draftFirst")} </Show>
      <A href="/price-lists" class={linkClass}>
        {t("prices.createList")}
      </A>
    </p>
  );
}
