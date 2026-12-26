import { Alert, Button, buttonClass, Card, SelectField, showToast, TextField } from "@platform/ui";
import { A, useNavigate } from "@solidjs/router";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import { createSignal, For, onCleanup, Show } from "solid-js";
import { createStore } from "solid-js/store";
import { MediaManager } from "../components/MediaManager.tsx";
import { PageHeader, QueryState } from "../components/Page.tsx";
import { NoPriceLists, priceListLabel } from "../components/ProductPrices.tsx";
import { contentLocales, errorMessage, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, submission, tenantHeader, unwrap } from "../lib/api.ts";
import { tenantKey } from "../lib/me.ts";
import { parseMoney } from "../lib/money.ts";
import { type Leftover, setLeftover } from "../lib/new-product.ts";
import { priceKey } from "../lib/prices.ts";
import { STATUSES } from "../lib/product-filter.ts";
import {
  CONTENT_LOCALES,
  type MediaDraft,
  type NewProductFields,
  newProduct,
  type ProductStatus,
} from "../lib/product-form.ts";
import { categoryOptions, useCategoryTree, useMarkets, usePriceLists } from "../lib/queries.ts";
import { stockChange } from "../lib/stock.ts";

const MAX_NAME_ATTEMPTS = 20;

export default function NewProduct() {
  const navigate = useNavigate();
  const qc = useQueryClient();
  const markets = useMarkets();
  const priceLists = usePriceLists();
  const categories = useCategoryTree();
  let alive = true;
  onCleanup(() => {
    alive = false;
  });

  const [name, setName] = createSignal("");
  const [media, setMedia] = createSignal<MediaDraft[]>([]);
  const [prices, setPrices] = createStore<Record<string, string>>({});
  const [stock, setStock] = createSignal("");
  const [category, setCategory] = createSignal("");
  const [status, setStatus] = createSignal<ProductStatus>("draft");
  const [checked, setChecked] = createSignal(false);
  const [uploading, setUploading] = createSignal(false);
  const [error, setError] = createSignal<string>();

  const market = () => markets.data?.items.find((m) => m.is_default);
  const locale = () => CONTENT_LOCALES.find((l) => l === market()?.default_locale) ?? "cs";
  const lists = () => {
    const main = market()?.id ?? "";
    return (priceLists.data?.items ?? [])
      .filter((l) => l.market_ids.length > 0)
      .sort((a, b) => Number(b.market_ids.includes(main)) - Number(a.market_ids.includes(main)));
  };
  const marketsOf = (list: Schemas["PriceList"]) =>
    (markets.data?.items ?? [])
      .filter((m) => list.market_ids.includes(m.id))
      .map((m) => m.name)
      .join(", ");
  const price = (list: Schemas["PriceList"]) => prices[list.id]?.trim() ?? "";
  const priceError = (list: Schemas["PriceList"]) =>
    checked() && price(list) !== "" && parseMoney(price(list)) === null
      ? t("errors.invalid_price")
      : undefined;
  const count = () => (stock().trim() === "" ? 0 : (stockChange(stock(), 0)?.after ?? -1));
  const valid = () =>
    name().trim() !== "" && count() >= 0 && !lists().some((list) => priceError(list));

  const submissionPerAttempt = Array.from({ length: MAX_NAME_ATTEMPTS }, submission);
  const adjustment = submission();
  const create = createMutation(() => ({
    mutationFn: async () => {
      const base = tenantKey();
      const header = tenantHeader();
      const fields: NewProductFields = {
        name: name(),
        locale: locale(),
        status: status(),
        media: media(),
        category_ids: category() ? [category()] : [],
      };
      const items = lists().map((list) => ({ list, text: price(list) }));
      const onHand = count();

      let product: Schemas["Product"] | undefined;
      for (let attempt = 1; !product; attempt++) {
        const body = newProduct(fields, attempt);
        try {
          product = await unwrap(
            api.POST("/admin/v1/products", {
              params: { header: { ...submissionPerAttempt[attempt - 1]?.header(body), ...header } },
              body,
            }),
          );
        } catch (err) {
          const taken =
            err instanceof ApiError && (err.code === "slug_taken" || err.code === "sku_taken");
          if (!taken || attempt === MAX_NAME_ATTEMPTS) throw err;
        }
      }

      const variant = product.variants[0]?.id ?? "";
      const left: Leftover = { id: product.id, prices: {}, stock: {} };
      for (const { list, text } of items) {
        const amount = parseMoney(text);
        if (amount === null) continue;
        try {
          await unwrap(
            api.PUT("/admin/v1/price-lists/{id}/prices", {
              params: { header, path: { id: list.id } },
              body: { items: [{ variant_id: variant, amount_minor: amount }] },
            }),
          );
        } catch (err) {
          left.prices[priceKey(list.id, variant)] = { price: text };
          left.priceError = t("editor.priceNotSaved", { reason: errorMessage(err) });
        }
      }
      if (onHand > 0) {
        const body = { on_hand: onHand, note: t("inventory.reason_opening") };
        try {
          await unwrap(
            api.POST("/admin/v1/inventory/{variant_id}/adjustments", {
              params: {
                header: { ...adjustment.header({ variant, ...body }), ...header },
                path: { variant_id: variant },
              },
              body,
            }),
          );
        } catch (err) {
          left.stock[variant] = { count: String(onHand) };
          left.stockError = t("editor.stockNotSaved", { reason: errorMessage(err) });
        }
      }
      return { product, left, base };
    },
    onSuccess: ({ product, left, base }) => {
      qc.setQueryData([...base, "product", product.id], product);
      for (const key of ["products", "categories", "inventory"])
        void qc.invalidateQueries({ queryKey: [...base, key] });
      if (!alive || JSON.stringify(base) !== JSON.stringify(tenantKey())) return;
      if (left.priceError || left.stockError) setLeftover(left);
      showToast({ title: t("editor.created"), closeLabel: t("common.close") });
      navigate(`/products/${product.id}`, { replace: true });
    },
    onError: (err) => {
      if (!alive) return;
      setError(errorMessage(err));
      document.getElementById("save-error")?.focus();
    },
  }));

  return (
    <>
      <PageHeader
        title={t("editor.titleNew")}
        description={t("editor.newLead")}
        back={{ href: "/products", label: t("nav.products") }}
      />
      <form
        class="flex max-w-3xl flex-col gap-4"
        novalidate
        onSubmit={(e) => {
          e.preventDefault();
          setChecked(true);
          setError(undefined);
          if (valid()) create.mutate();
        }}
      >
        <Show when={error()}>
          <div id="save-error" tabindex="-1" class="outline-none">
            <Alert tone="error">{error()}</Alert>
          </div>
        </Show>
        <Card>
          <div class="flex flex-col gap-6">
            <TextField
              label={t("editor.name")}
              description={t(`editor.nameIn_${locale()}`)}
              value={name()}
              onChange={setName}
              maxLength={300}
              required
              error={checked() && name().trim() === "" && t("editor.nameMissing")}
            />
            <div class="flex flex-col gap-2">
              <p class="text-sm font-semibold text-heading">{t("editor.media")}</p>
              <MediaManager
                media={media()}
                variants={[]}
                onChange={setMedia}
                onUploading={setUploading}
              />
            </div>
            <QueryState query={priceLists}>
              {() => (
                <div class="grid items-start gap-4 @lg:grid-cols-3">
                  <Show when={lists().length === 0}>
                    <div class="flex flex-col gap-2 @lg:col-span-2">
                      <p class="text-sm font-semibold text-heading">{t("products.colPrice")}</p>
                      <NoPriceLists canWait />
                    </div>
                  </Show>
                  <For each={lists()}>
                    {(list) => (
                      <TextField
                        label={t("prices.price", { currency: priceListLabel(list, lists()) })}
                        description={
                          marketsOf(list)
                            ? t("prices.withTaxOptional", { markets: marketsOf(list) })
                            : t("prices.withTax")
                        }
                        value={prices[list.id] ?? ""}
                        onChange={(v) => setPrices(list.id, v)}
                        inputMode="decimal"
                        inputClass="figures text-right"
                        error={priceError(list)}
                      />
                    )}
                  </For>
                  <TextField
                    label={t("inventory.onHand")}
                    description={t("editor.stockHint")}
                    value={stock()}
                    onChange={setStock}
                    inputMode="numeric"
                    inputClass="figures text-right"
                    placeholder="0"
                    error={checked() && count() < 0 && t("errors.invalid_quantity")}
                  />
                </div>
              )}
            </QueryState>
            <div class="grid items-start gap-4 @lg:grid-cols-2">
              <SelectField
                label={t("products.category")}
                value={category()}
                options={[
                  { value: "", label: t("common.none") },
                  ...categoryOptions(categories.data?.items ?? [], contentLocales()),
                ]}
                onChange={setCategory}
              />
              <SelectField
                label={t("editor.status")}
                value={status()}
                options={STATUSES.filter((s) => s !== "archived").map((s) => ({
                  value: s,
                  label: t(`status.${s}`),
                }))}
                description={t(`editor.statusHint_${status()}`)}
                onChange={(v) => setStatus(v as ProductStatus)}
              />
            </div>
          </div>
        </Card>
        <div class="flex flex-wrap items-center gap-2">
          <Button type="submit" variant="confirm" loading={create.isPending} disabled={uploading()}>
            {t(status() === "draft" ? "editor.createDraft" : "editor.create")}
          </Button>
          <A href="/products" class={buttonClass()}>
            {t("common.cancel")}
          </A>
          <Show when={uploading()}>
            <p class="text-sm text-muted-foreground" aria-live="polite">
              {t("editor.waitForUpload")}
            </p>
          </Show>
        </div>
      </form>
    </>
  );
}
