import {
  Alert,
  Badge,
  Button,
  buttonClass,
  Card,
  ConfirmDialog,
  EmptyState,
  Icon,
  linkClass,
  SearchBox,
  showToast,
  Tabs,
  TextField,
} from "@platform/ui";
import { A, useParams } from "@solidjs/router";
import {
  createInfiniteQuery,
  createMutation,
  createQuery,
  useQueryClient,
} from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, on, Show } from "solid-js";
import { Picture } from "../components/order/shared.tsx";
import { PageHeader, QueryState, Th, tableClass, tdClass } from "../components/Page.tsx";
import { PriceListDialog } from "../components/PriceListDialog.tsx";
import { RowMenu } from "../components/Row.tsx";
import { errorMessage, locale, plural, productName, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { keepRowsOfSameShop, tenantKey, useMembership } from "../lib/me.ts";
import { formatMoney, minorToInput } from "../lib/money.ts";
import {
  type KnownPrices,
  priceChanges,
  sharedText,
  type TypedAmounts,
  withoutUnchanged,
} from "../lib/price-list.ts";
import { useMarkets } from "../lib/queries.ts";
import { useSearchText } from "../lib/search-text.ts";

type Product = Schemas["PriceListProduct"];
type Variant = Schemas["PriceListVariant"];

const VIEWS = ["all", "unpriced"] as const;
type View = (typeof VIEWS)[number];

interface Goods {
  id: string;
  name: string;
}

function createSheet() {
  const [known, setKnown] = createSignal<KnownPrices>({});
  const [owners, setOwners] = createSignal<Record<string, Product>>({});
  const [typed, setTyped] = createSignal<TypedAmounts>({});
  return { known, setKnown, owners, setOwners, typed, setTyped };
}
type Sheet = ReturnType<typeof createSheet>;

const sheetsKeptWhileAway = new Map<string, Sheet>();
function sheetOf(identity: string): Sheet {
  const sheet = sheetsKeptWhileAway.get(identity) ?? createSheet();
  sheetsKeptWhileAway.set(identity, sheet);
  return sheet;
}

export default function PriceListPrices() {
  const params = useParams();
  const id = () => params.id ?? "";
  const list = createQuery(() => ({
    queryKey: tenantKey("price-lists", id()),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/price-lists/{id}", {
          params: { header: tenantHeader(), path: { id: id() } },
        }),
      ),
  }));
  return (
    <Show
      when={!list.isError && list.data}
      fallback={<QueryState query={list}>{() => null}</QueryState>}
    >
      {(l) => (
        <Show keyed when={JSON.stringify(tenantKey("price-list-view", l().id))}>
          {(identity) => <Prices list={l()} sheet={sheetOf(identity)} />}
        </Show>
      )}
    </Show>
  );
}

function Prices(props: { list: Schemas["PriceList"]; sheet: Sheet }) {
  const { known, setKnown, owners, setOwners, typed, setTyped } = props.sheet;
  const qc = useQueryClient();
  const { can } = useMembership();
  const markets = useMarkets();
  const { q, text, setText } = useSearchText();
  const [view, setView] = createSignal<View>("all");
  const [settings, setSettings] = createSignal(false);
  const [stopping, setStopping] = createSignal<Goods>();
  const [opened, setOpened] = createSignal<ReadonlySet<string>>(new Set());
  const [target, setTarget] = createSignal<string>();
  const [justSaved, setJustSaved] = createSignal<ReadonlySet<string>>(new Set());
  const key = () => tenantKey("price-list-prices", props.list.id);

  const pages = createInfiniteQuery(() => ({
    queryKey: [...key(), view(), q()],
    queryFn: ({ pageParam }) =>
      unwrap(
        api.GET("/admin/v1/price-lists/{id}/prices", {
          params: {
            header: tenantHeader(),
            path: { id: props.list.id },
            query: {
              products: true,
              unpriced: view() === "unpriced" || undefined,
              q: q() || undefined,
              limit: 25,
              cursor: pageParam,
            },
          },
        }),
      ),
    refetchOnMount: "always",
    placeholderData: keepRowsOfSameShop,
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  }));
  const products = () => pages.data?.pages.flatMap((p) => p.products ?? []) ?? [];
  createEffect(
    on(
      () => pages.data,
      (data) => {
        const next = { ...known() };
        const goods = { ...owners() };
        for (const page of data?.pages ?? []) {
          for (const p of page.products ?? [])
            for (const v of p.variants) {
              next[v.id] = undefined;
              goods[v.id] = p;
            }
          for (const price of page.items) next[price.variant_id] = price;
        }
        setKnown(next);
        setOwners(goods);
      },
    ),
  );

  const changes = createMemo(() => priceChanges(typed(), known()));
  const problems = () => Object.keys(changes().problems);
  const changed = () => changes().items.length + problems().length;
  const priceText = (variant: string) =>
    typed()[variant] ?? minorToInput(known()[variant]?.amount_minor);
  const type = (variants: readonly Variant[], value: string) =>
    setTyped({ ...typed(), ...Object.fromEntries(variants.map((v) => [v.id, value])) });

  const fieldId = (id: string) => `price-${id}`;
  const firstProblem = createMemo(() => {
    const owner = owners()[problems()[0] ?? ""];
    const variant = owner?.variants.find((v) => changes().problems[v.id]);
    return owner && variant ? { owner, variant } : undefined;
  });
  const showProblem = () => {
    const first = firstProblem();
    if (!first) return;
    const { owner, variant } = first;
    const together =
      owner.variants.length > 1 &&
      owner.variants.every((v) => changes().problems[v.id]) &&
      sharedText(owner.variants.map((v) => priceText(v.id))) !== undefined;
    const id = together ? owner.id : variant.id;
    if (!together) setOpened(new Set([...opened(), owner.id]));
    if (!products().some((p) => p.id === owner.id)) {
      setView("all");
      setText(variant.sku);
    }
    setTarget(id);
  };
  createEffect(
    on([target, products, opened], ([id]) => {
      if (!id) return;
      setTimeout(() => {
        const input = document.getElementById(fieldId(id))?.querySelector("input");
        if (!input) return;
        setTarget(undefined);
        input.scrollIntoView({ block: "center" });
        input.focus({ preventScroll: true });
      });
    }),
  );

  const reload = () => {
    void qc.invalidateQueries({ queryKey: tenantKey("price-history") });
    return qc.invalidateQueries({ queryKey: key() });
  };
  const save = createMutation(() => ({
    mutationFn: (items: Schemas["PriceItem"][]) =>
      unwrap(
        api.PUT("/admin/v1/price-lists/{id}/prices", {
          params: { header: tenantHeader(), path: { id: props.list.id } },
          body: { items },
        }),
      ),
    onSuccess: async (saved) => {
      setKnown({ ...known(), ...Object.fromEntries(saved.items.map((p) => [p.variant_id, p])) });
      setTyped(
        withoutUnchanged(
          typed(),
          saved.items.map((p) => p.variant_id),
          known(),
        ),
      );
      setJustSaved(new Set(saved.items.map((p) => p.variant_id)));
      showToast({ title: t("prices.saved"), closeLabel: t("common.close") });
      await reload();
    },
  }));
  const pricesAreMoving = () => save.isPending || pages.isFetching;
  const leave = (variants: readonly string[]) => {
    if (!pricesAreMoving()) setTyped(withoutUnchanged(typed(), variants, known()));
  };
  const stop = createMutation(() => ({
    mutationFn: (variant: string) =>
      unwrap(
        api.DELETE("/admin/v1/price-lists/{id}/prices/{variant_id}", {
          params: { header: tenantHeader(), path: { id: props.list.id, variant_id: variant } },
        }),
      ),
    onSuccess: async (_, variant) => {
      setKnown({ ...known(), [variant]: undefined });
      setTyped(Object.fromEntries(Object.entries(typed()).filter(([v]) => v !== variant)));
      setStopping(undefined);
      showToast({ title: t("priceLists.stopped"), closeLabel: t("common.close") });
      await reload();
    },
    onError: (err) => {
      setStopping(undefined);
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
    },
  }));

  const about = () => {
    const names = (markets.data?.items ?? [])
      .filter((m) => props.list.market_ids.includes(m.id))
      .map((m) => m.name);
    return t("priceLists.about", {
      currency: props.list.currency,
      markets: names.length ? t("priceLists.forMarkets", { markets: names.join(", ") }) : "",
    });
  };

  const problemText = (variants: readonly Variant[]) => {
    const variant = variants.find((v) => changes().problems[v.id]);
    if (!variant) return undefined;
    if (changes().problems[variant.id] === "unreadable") return t("errors.invalid_price");
    return t("priceLists.notBelowBefore", {
      amount: formatMoney(
        known()[variant.id]?.compare_at_minor ?? 0,
        props.list.currency,
        locale(),
      ),
    });
  };
  const field = (id: string, label: string, variants: readonly Variant[]) => {
    const shared = () => sharedText(variants.map((v) => priceText(v.id)));
    const said = () => {
      const all = variants.length > 1;
      if (shared() === undefined) return undefined;
      if (variants.some((v) => typed()[v.id] !== undefined))
        return all ? plural("priceLists.changesAll", variants.length) : t("priceLists.notSavedYet");
      if (!variants.some((v) => justSaved().has(v.id))) return undefined;
      return all ? plural("priceLists.savedAll", variants.length) : t("priceLists.savedOne");
    };
    return (
      <div
        id={fieldId(id)}
        class="ml-auto w-fit max-w-40 text-right"
        onFocusOut={() => leave(variants.map((v) => v.id))}
      >
        <TextField
          class="items-end"
          hideLabel
          label={label}
          placeholder={shared() === undefined ? t("priceLists.varies") : t("priceLists.notSold")}
          value={shared() ?? ""}
          onChange={(value) => type(variants, value)}
          error={problemText(variants)}
          inputMode="decimal"
          inputClass="figures w-28 text-right"
        />
        <Show
          when={said()}
          fallback={
            <Show when={variants.length > 1}>
              <p class="mt-0.5 text-xs text-muted-foreground">
                {plural("priceLists.allVariants", variants.length)}
              </p>
            </Show>
          }
        >
          {(text) => <p class="mt-0.5 text-xs font-semibold text-heading">{text()}</p>}
        </Show>
      </div>
    );
  };
  const before = (variants: readonly Variant[]) => {
    const minor = [...new Set(variants.map((v) => known()[v.id]?.compare_at_minor))];
    return minor.length === 1 && minor[0] != null
      ? t("priceLists.before", { amount: formatMoney(minor[0], props.list.currency, locale()) })
      : undefined;
  };
  const Before = (p: { variants: readonly Variant[] }) => (
    <Show when={before(p.variants)}>
      {(note) => <p class="figures mt-0.5 text-right text-xs text-muted-foreground">{note()}</p>}
    </Show>
  );
  const stopMenu = (goods: Goods) => (
    <Show when={known()[goods.id]}>
      <RowMenu
        name={goods.name}
        items={[{ label: t("priceLists.stop"), onSelect: () => setStopping(goods) }]}
      />
    </Show>
  );
  const variantName = (v: Variant) => v.name.map(productName).join(" / ") || v.sku;
  const toggle = (product: string) => {
    const next = new Set(opened());
    if (!next.delete(product)) next.add(product);
    setOpened(next);
  };

  const row = (p: Product) => {
    const name = productName(p.name);
    const single = p.variants.length === 1 ? p.variants[0] : undefined;
    const open = () => !single && opened().has(p.id);
    return (
      <>
        <tr>
          <td class={`${tdClass} @max-2xl:pr-0`}>
            <div class="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-3">
              <div class={single ? "row-span-2" : "@2xl:row-span-2"}>
                <Picture image={p.image} />
              </div>
              <span class="flex flex-wrap items-center gap-x-2">
                <A
                  class="wrap-anywhere py-0.5 font-semibold text-heading hover:text-accent-700 hover:underline"
                  href={`/products/${p.id}`}
                >
                  {name}
                </A>
                <Show when={p.status === "draft"}>
                  <Badge>{t("priceLists.draft")}</Badge>
                </Show>
              </span>
              <Show
                when={!single}
                fallback={<p class="wrap-anywhere text-xs text-muted-foreground">{single?.sku}</p>}
              >
                <button
                  type="button"
                  class="flex min-h-control-sm items-center gap-1 rounded-sm text-left text-sm text-muted-foreground hover:text-heading @max-2xl:col-span-2"
                  aria-expanded={open()}
                  onClick={() => toggle(p.id)}
                >
                  <Icon name={open() ? "chevron-down" : "chevron-right"} />
                  {open()
                    ? t("priceLists.hideVariants")
                    : t("priceLists.showVariants", { n: String(p.variants.length) })}
                  <span class="sr-only">: {name}</span>
                </button>
              </Show>
            </div>
          </td>
          <td class={`${tdClass}`}>
            {field(
              single?.id ?? p.id,
              t(single ? "priceLists.priceOf" : "priceLists.priceOfAll", { name }),
              p.variants,
            )}
            <Before variants={p.variants} />
          </td>
          <td class={`${tdClass} w-10 @max-2xl:pl-0`}>
            <Show when={single}>{(v) => stopMenu({ id: v().id, name })}</Show>
          </td>
        </tr>
        <Show when={open()}>
          <For each={p.variants}>
            {(v) => {
              const full = `${name}, ${variantName(v)}`;
              return (
                <tr class="bg-subtle">
                  <td class={`${tdClass} pl-8! @2xl:pl-16!`}>
                    {variantName(v)}
                    <p class="wrap-anywhere text-xs text-muted-foreground">{v.sku}</p>
                  </td>
                  <td class={`${tdClass}`}>
                    {field(v.id, t("priceLists.priceOf", { name: full }), [v])}
                    <Before variants={[v]} />
                  </td>
                  <td class={`${tdClass} w-10 @max-2xl:pl-0`}>
                    {stopMenu({ id: v.id, name: full })}
                  </td>
                </tr>
              );
            }}
          </For>
        </Show>
      </>
    );
  };

  const empty = () => {
    if (q())
      return (
        <EmptyState
          icon="search"
          title={t("priceLists.noMatch")}
          description={t("priceLists.noMatchDesc")}
          action={<Button onClick={() => setText("")}>{t("common.clearSearch")}</Button>}
        />
      );
    return view() === "unpriced" ? (
      <EmptyState
        icon="check-circle"
        title={t("priceLists.allPriced")}
        description={t("priceLists.allPricedDesc")}
      />
    ) : (
      <EmptyState
        icon="package"
        title={t("priceLists.none")}
        description={t("priceLists.noneDesc")}
        action={
          <A class={linkClass} href="/products/new">
            {t("products.new")}
          </A>
        }
      />
    );
  };

  const table = () => (
    <>
      <SearchBox
        class="mb-4"
        label={t("priceLists.search")}
        placeholder={t("priceLists.search")}
        clearLabel={t("common.clearSearch")}
        value={text()}
        onChange={setText}
      />
      <QueryState query={pages}>
        {(data) => (
          <Show when={products().length > 0} fallback={empty()}>
            <Card
              padding="none"
              footer={
                pages.hasNextPage ? (
                  <Button
                    loading={pages.isFetchingNextPage}
                    onClick={() => void pages.fetchNextPage()}
                  >
                    {t("common.loadMore")}
                  </Button>
                ) : undefined
              }
            >
              <p
                role="status"
                class="border-b border-border bg-subtle px-4 sm:px-5 py-2 text-sm text-muted-foreground"
              >
                {plural("priceLists.products", data.pages[0]?.total ?? 0)}
              </p>
              <table class={tableClass}>
                <thead>
                  <tr>
                    <Th>{t("priceLists.product")}</Th>
                    <Th class="text-right">
                      {t("prices.price", { currency: props.list.currency })}
                    </Th>
                    <Th srOnly>{t("common.actions")}</Th>
                  </tr>
                </thead>
                <tbody>
                  <For each={products()}>{row}</For>
                </tbody>
              </table>
            </Card>
          </Show>
        )}
      </QueryState>
    </>
  );

  return (
    <>
      <PageHeader
        title={props.list.name}
        description={about()}
        back={{ href: "/price-lists", label: t("priceLists.title") }}
        actions={
          <Show when={can("admin")}>
            <button type="button" class={buttonClass({})} onClick={() => setSettings(true)}>
              {t("priceLists.settings")}
            </button>
          </Show>
        }
      />
      <Tabs
        label={t("priceLists.views.label")}
        value={view()}
        onChange={(v) => setView(VIEWS.find((x) => x === v) ?? "all")}
        items={VIEWS.map((value) => ({
          value,
          label: t(`priceLists.views.${value}`),
          content: table,
        }))}
      />
      <Show when={products().length > 0 || changed() > 0}>
        <div class="sticky bottom-[calc(var(--bottom-bar)+0.75rem)] z-20 mt-4 grid gap-2 rounded-lg border border-border-strong bg-card p-3 shadow-overlay">
          <div class="flex flex-wrap items-center gap-2">
            <Show
              when={changed() > 0}
              fallback={
                <p class="mr-auto text-sm text-muted-foreground">{t("priceLists.howSaved")}</p>
              }
            >
              <span role="status" class="figures mr-auto text-sm font-semibold text-heading">
                {plural("priceLists.changed", changed())}
              </span>
              <Button
                disabled={save.isPending}
                onClick={() => {
                  save.reset();
                  setTyped({});
                }}
              >
                {t("priceLists.discard")}
              </Button>
            </Show>
            <Button
              variant="confirm"
              loading={save.isPending}
              disabled={changed() === 0 || problems().length > 0}
              onClick={() => save.mutate(changes().items)}
            >
              {t("prices.save")}
            </Button>
          </div>
          <Show when={problems().length > 0}>
            <p class="flex flex-wrap items-center gap-x-3 text-sm text-error-700">
              <span>
                {plural("priceLists.problems", problems().length)}
                <Show when={firstProblem()}>
                  {(first) => (
                    <>
                      {". "}
                      {productName(first().owner.name)}: {problemText([first().variant])}
                    </>
                  )}
                </Show>
              </span>
              <Button size="small" onClick={showProblem}>
                {plural("priceLists.showProblem", problems().length)}
              </Button>
            </p>
          </Show>
          <Show when={save.isError}>
            <Alert tone="error">{errorMessage(save.error)}</Alert>
          </Show>
        </div>
      </Show>
      <ConfirmDialog
        open={stopping() !== undefined}
        onOpenChange={(open) => !open && setStopping(undefined)}
        title={t("priceLists.stopTitle", { name: stopping()?.name ?? "" })}
        description={t("priceLists.stopDesc")}
        confirmLabel={t("priceLists.stop")}
        cancelLabel={t("common.cancel")}
        danger
        pending={stop.isPending}
        onConfirm={() => {
          const goods = stopping();
          if (goods) stop.mutate(goods.id);
        }}
      />
      <Show when={settings()}>
        <PriceListDialog list={props.list} onClose={() => setSettings(false)} />
      </Show>
    </>
  );
}
