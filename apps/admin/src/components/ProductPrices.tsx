import {
  Alert,
  Badge,
  Button,
  Collapse,
  controlClass,
  FormGroup,
  linkClass,
  showToast,
  TextField,
} from "@platform/ui";
import { A } from "@solidjs/router";
import { createMutation, createQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, createUniqueId, For, onCleanup, Show } from "solid-js";
import { errorMessage, formatDateTime, locale, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import {
  formatMoney,
  fromLocalInput,
  minorToInput,
  parseMoney,
  toLocalInput,
} from "../lib/money.ts";
import { usePriceLists } from "../lib/queries.ts";
import { QueryState, Th, tableClass, tdClass } from "./Page.tsx";
import { StockChangeRow, type StockEdit, StockInput } from "./StockEdit.tsx";

type PriceList = Schemas["PriceList"];
type History = Schemas["VariantPriceHistory"];

export interface PricedVariant {
  id: string;
  sku: string;
  label: string;
}

interface Row {
  price: string;
  compareAt: string;
}

/** Fields typed but not saved, by price list and variant. */
export type TypedPrices = Record<string, Partial<Row> | undefined>;

export const priceKey = (listId: string, variantId: string) => `${listId}/${variantId}`;

/** "CZK", or the list's name when several lists share the currency. */
export function priceListLabel(list: PriceList, lists: readonly PriceList[]): string {
  return lists.filter((l) => l.currency === list.currency).length > 1 ? list.name : list.currency;
}

function useProductStock(productId: () => string) {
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
                <Th>{t("prices.from")}</Th>
                <Th>{t("prices.to")}</Th>
                <Th class="text-right">{t("prices.amount")}</Th>
                <Th>{t("prices.cause")}</Th>
              </tr>
            </thead>
            <tbody>
              <For each={props.entry?.intervals ?? []}>
                {(i) => (
                  <tr>
                    <td class={`${tdClass} figures text-xs`}>{formatDateTime(i.valid_from)}</td>
                    <td class={`${tdClass} figures text-xs`}>
                      {i.valid_to ? formatDateTime(i.valid_to) : t("prices.now")}
                    </td>
                    <td class={`${tdClass} figures text-right`}>
                      {formatMoney(i.amount_minor, props.list.currency, locale())}
                    </td>
                    <td class={tdClass}>{t(`prices.cause_${i.cause}`)}</td>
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
  setTyped: (key: string, fields: Partial<Row> | undefined) => void;
  stock: StockEdit;
  detailsOpen: boolean;
  onDetails: (open: boolean) => void;
  /** Whether prices are typed that "Save prices" would store. */
  onPending: (pending: boolean) => void;
  onSaved?: () => void;
}

function PriceTable(props: PricesProps & { lists: PriceList[] }) {
  const qc = useQueryClient();
  const [asOf, setAsOf] = createSignal("");
  const asOfId = createUniqueId();
  const history = createQuery(() => ({
    queryKey: tenantKey("price-history", props.productId, asOf()),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/products/{id}/price-history", {
          params: {
            header: tenantHeader(),
            path: { id: props.productId },
            query: { at: fromLocalInput(asOf()) ?? undefined },
          },
        }),
      ),
    placeholderData: (previous) => previous,
  }));
  const levels = useProductStock(() => props.productId);
  const level = (variantId: string) => levels.data?.find((l) => l.variant_id === variantId);
  const [error, setError] = createSignal<string>();

  const label = (list: PriceList) => priceListLabel(list, props.lists);
  const money = (list: PriceList, minor: number) => formatMoney(minor, list.currency, locale());
  const entry = (list: PriceList, variantId: string) =>
    history.data?.items.find((h) => h.variant_id === variantId && h.price_list_id === list.id);
  const row = (list: PriceList, variantId: string): Row => {
    const p = entry(list, variantId)?.price;
    return {
      price: minorToInput(p?.amount_minor),
      compareAt: minorToInput(p?.compare_at_minor),
      ...props.typed[priceKey(list.id, variantId)],
    };
  };
  const refresh = async () => {
    void qc.invalidateQueries({ queryKey: tenantKey("products") });
    await qc.invalidateQueries({ queryKey: tenantKey("price-history", props.productId) });
  };

  /** Only changed rows are sent (the API needs 1-1000 items). `NaN` marks an invalid price. */
  const changes = (list: PriceList) =>
    props.variants.flatMap((v) => {
      const r = row(list, v.id);
      if (r.price.trim() === "") return [];
      const amount = parseMoney(r.price) ?? Number.NaN;
      const compare = r.compareAt.trim() === "" ? null : (parseMoney(r.compareAt) ?? Number.NaN);
      const current = entry(list, v.id)?.price;
      const same =
        current?.amount_minor === amount && (current?.compare_at_minor ?? null) === compare;
      return same ? [] : [{ variant_id: v.id, amount_minor: amount, compare_at_minor: compare }];
    });
  const pending = () =>
    history.data !== undefined && props.lists.some((list) => changes(list).length > 0);
  createEffect(() => props.onPending(pending()));
  onCleanup(() => props.onPending(false));

  const save = createMutation(() => ({
    mutationFn: async () => {
      const work = props.lists
        .map((list) => ({ list, items: changes(list) }))
        .filter((w) => w.items.length > 0);
      if (
        work.some((w) =>
          w.items.some((i) => Number.isNaN(i.amount_minor) || Number.isNaN(i.compare_at_minor)),
        )
      )
        throw new Error("invalid_price");
      const saved: PriceList[] = [];
      try {
        for (const { list, items } of work) {
          await unwrap(
            api.PUT("/admin/v1/price-lists/{id}/prices", {
              params: { header: tenantHeader(), path: { id: list.id } },
              body: { items },
            }),
          );
          saved.push(list);
        }
      } finally {
        if (saved.length > 0) await refresh();
        for (const list of saved)
          for (const v of props.variants) props.setTyped(priceKey(list.id, v.id), undefined);
      }
    },
    onSuccess: () => {
      setError(undefined);
      props.onSaved?.();
      showToast({ title: t("prices.saved"), closeLabel: t("common.close") });
    },
    onError: (err) =>
      setError(
        err instanceof Error && err.message === "invalid_price"
          ? t("errors.invalid_price")
          : errorMessage(err),
      ),
  }));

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

  const onSale = (list: PriceList, h: History | undefined) => (
    <Show when={h?.omnibus.on_sale}>
      {/* A percentage may only be advertised when the Omnibus claim holds. */}
      <Badge tone="info">
        {h?.omnibus.claim && h?.omnibus.discount_percent != null
          ? t("prices.onSale", { percent: String(h?.omnibus.discount_percent) })
          : t("prices.onSaleNoClaim")}
      </Badge>
      <span class="figures text-xs text-muted-foreground">
        {money(list, h?.omnibus.current_minor ?? 0)}
      </span>
    </Show>
  );
  const lowest = (list: PriceList, h: History | undefined) =>
    h?.omnibus.reference_minor != null ? money(list, h.omnibus.reference_minor) : "—";
  const current = (list: PriceList, h: History | undefined) =>
    h?.omnibus.current_minor != null ? money(list, h.omnibus.current_minor) : t("prices.notSold");

  return (
    <QueryState query={history}>
      {() => (
        <div class="@container flex flex-col gap-4">
          <div class="overflow-x-auto rounded-md border border-border">
            <table class={tableClass}>
              <thead>
                <tr>
                  <Th class="@max-lg:px-2">{t("editor.variant")}</Th>
                  <Show when={props.lists.length > 0}>
                    <Th class="@max-lg:px-2">{t("prices.priceWithTax")}</Th>
                  </Show>
                  <Th class="text-right @max-lg:px-2">{t("inventory.onHand")}</Th>
                </tr>
              </thead>
              <tbody>
                <For each={props.variants}>
                  {(v) => (
                    <>
                      <tr>
                        <th
                          scope="row"
                          class={`${tdClass} text-left font-semibold text-heading @max-lg:px-2`}
                        >
                          <VariantName variant={v} />
                        </th>
                        <Show when={props.lists.length > 0}>
                          <td class={`${tdClass} @max-lg:px-2`}>
                            <div class="flex flex-wrap gap-x-6 gap-y-2">
                              <For each={props.lists}>
                                {(list) => (
                                  <div class="flex max-w-full flex-wrap items-center gap-x-2 gap-y-1">
                                    <div class="flex items-center gap-1.5">
                                      <TextField
                                        class="w-21 @lg:w-28"
                                        hideLabel
                                        label={`${t("prices.price", { currency: label(list) })}: ${v.label}`}
                                        placeholder={t("prices.notSold")}
                                        value={row(list, v.id).price}
                                        onChange={(price) =>
                                          props.setTyped(priceKey(list.id, v.id), { price })
                                        }
                                        inputMode="decimal"
                                        inputClass="figures text-right @max-lg:px-2"
                                      />
                                      <span
                                        aria-hidden="true"
                                        class="text-xs text-muted-foreground"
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
                        <td class={`${tdClass} text-right @max-lg:px-2`}>
                          <Show when={level(v.id)} fallback="…">
                            {(l) => (
                              <>
                                <StockInput stock={props.stock} level={l()} name={v.label} />
                                <Show when={l().track && l().reserved > 0}>
                                  <span class="block text-xs text-muted-foreground">
                                    {t("inventory.reservedShort", { n: String(l().reserved) })}
                                  </span>
                                </Show>
                              </>
                            )}
                          </Show>
                        </td>
                      </tr>
                      <Show when={level(v.id)}>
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
          <Show when={error()}>
            <Alert tone="error">{error()}</Alert>
          </Show>
          <div class="flex flex-wrap items-center justify-between gap-3">
            <A href={`/inventory?product=${props.productId}`} class={`${linkClass} text-sm`}>
              {t("inventory.openInventory")}
            </A>
            <Show when={props.lists.length > 0}>
              <Button
                variant={pending() ? "confirm" : "default"}
                category={pending() ? "secondary" : "primary"}
                onClick={() => save.mutate()}
                loading={save.isPending}
                disabled={!pending()}
              >
                {t("prices.save")}
              </Button>
            </Show>
          </div>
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
                              <Th>{t("editor.variant")}</Th>
                              <Th>{t("prices.compareAt", { currency: label(list) })}</Th>
                              <Th class="hidden text-right @xl:table-cell">
                                {t("prices.current")}
                              </Th>
                              <Th class="hidden text-right @xl:table-cell">
                                {t("prices.omnibus")}
                              </Th>
                              <Th srOnly>{t("common.actions")}</Th>
                            </tr>
                          </thead>
                          <tbody>
                            <For each={props.variants}>
                              {(v) => {
                                const h = () => entry(list, v.id);
                                return (
                                  <tr>
                                    <th
                                      scope="row"
                                      class={`${tdClass} text-left font-semibold text-heading`}
                                    >
                                      {v.label}
                                      <span class="figures block text-xs font-normal text-muted-foreground @xl:hidden">
                                        {t("prices.current")}: {current(list, h())}
                                        <br />
                                        {t("prices.omnibus")}: {lowest(list, h())}
                                      </span>
                                    </th>
                                    <td class={`${tdClass} w-28`}>
                                      <TextField
                                        hideLabel
                                        label={`${t("prices.compareAt", { currency: label(list) })}: ${v.label}`}
                                        value={row(list, v.id).compareAt}
                                        onChange={(compareAt) =>
                                          props.setTyped(priceKey(list.id, v.id), { compareAt })
                                        }
                                        inputMode="decimal"
                                        inputClass="figures text-right"
                                      />
                                    </td>
                                    <td
                                      class={`${tdClass} figures hidden text-right @xl:table-cell`}
                                    >
                                      {current(list, h())}
                                    </td>
                                    <td
                                      class={`${tdClass} figures hidden text-right @xl:table-cell`}
                                    >
                                      {lowest(list, h())}
                                    </td>
                                    <td class={`${tdClass} text-right`}>
                                      <Show when={h()?.price}>
                                        <Button
                                          category="tertiary"
                                          size="small"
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
                            <PriceHistory list={list} label={v.label} entry={entry(list, v.id)} />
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
      )}
    </QueryState>
  );
}

/** Prices and stock of every variant; compare-at prices, Omnibus figures and history folded. */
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

export function NoPriceLists() {
  return (
    <p class="text-sm text-muted-foreground">
      {t("prices.noLists")}{" "}
      <A href="/price-lists" class={linkClass}>
        {t("nav.priceLists")}
      </A>
    </p>
  );
}
