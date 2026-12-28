import { Alert, Badge, Button, Card, linkClass, SelectField, showToast } from "@platform/ui";
import { A } from "@solidjs/router";
import { createSignal, For, Show } from "solid-js";
import { errorMessage, locale, plural, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../lib/api.ts";
import { formatMoney, parseMoney } from "../lib/money.ts";
import { download } from "../lib/portability.ts";
import { useMarkets } from "../lib/queries.ts";
import { Th, tableClass, tdClass } from "./Page.tsx";

type Report = Schemas["DataImportReport"];
type Format = "semicolon" | "comma";
type Market = Schemas["Market"];

const FIELDS = [
  "product_id",
  "variant_id",
  "title",
  "status",
  "brand",
  "description",
  "categories",
  "size_guide",
  "sku",
  "gtin",
  "weight_g",
  "stock",
  "images",
  "handle",
] as const;

const PICTURE_PROBLEMS = ["invalid_image", "image_failed", "too_many_images"] as const;

const PROBLEMS = [
  "duplicate_sku",
  "unknown_product",
  "unknown_variant",
  "sku_taken",
  "missing",
  "missing_title",
  "malformed_row",
  "conflicting_value",
  "invalid_status",
  "invalid_sku",
  "invalid_gtin",
  "invalid_weight",
  "invalid_amount",
  "price_above_compare_at",
  "invalid_stock",
  "negative_stock",
  "below_reserved",
  "invalid_category",
  "unknown_size_guide",
  "too_long",
  "invalid_text",
  "missing_option_name",
  "invalid_variants",
  "gift_card",
  "unsupported_type",
  "any_value",
  "missing_parent",
  "too_many_options",
  "no_variants",
  "disabled_variant",
  "shared_stock",
  ...PICTURE_PROBLEMS,
] as const;

const STATUSES = ["draft", "active", "archived"] as const;

function pricedMarkets(field: string, markets: Market[]): Market[] {
  const codes = field.startsWith("price_") ? field.slice("price_".length).split("+") : [];
  return markets.filter((m) => codes.includes(m.code));
}

function productFieldLabel(field: string, markets: Market[]): string {
  const known = FIELDS.find((f) => f === field);
  if (known) return t(`data.products.field_${known}`);
  const priced = pricedMarkets(field, markets).map((m) => m.name);
  if (priced.length) return t("data.products.field_price", { market: priced.join(", ") });
  const option = /^option(\d)_(name|value)$/.exec(field);
  if (!option) return field;
  const n = option[1] ?? "";
  return option[2] === "name"
    ? t("data.products.field_option_name", { n })
    : t("data.products.field_option_value", { n });
}

function shownValue(field: string, value: string, markets: Market[]): string {
  const [market] = pricedMarkets(field, markets);
  const amount = market && parseMoney(value);
  if (market && amount != null) return formatMoney(amount, market.currency, locale());
  const status = field === "status" && STATUSES.find((s) => s === value);
  return status ? t(`status.${status}`) : value;
}

export function ProductProblem(props: { error: Schemas["RowError"] }) {
  const markets = useMarkets();
  const known = () => PROBLEMS.find((code) => code === props.error.code);
  return (
    <>
      <Show when={props.error.rows?.length}>{t("data.products.refused")} </Show>
      <Show when={props.error.field}>
        {(field) => (
          <span class="font-semibold">
            {productFieldLabel(field(), markets.data?.items ?? [])}:{" "}
          </span>
        )}
      </Show>
      <Show when={known()} fallback={props.error.detail}>
        {(code) => t(`data.products.error_${code()}`)}
      </Show>
      <Show when={PICTURE_PROBLEMS.some((code) => code === props.error.code)}>
        <p class="text-xs text-muted-foreground">{props.error.detail}</p>
      </Show>
    </>
  );
}

export function ProductExport() {
  const [format, setFormat] = createSignal<Format>(locale() === "en" ? "comma" : "semicolon"),
    [busy, setBusy] = createSignal(false);
  const save = async () => {
    setBusy(true);
    try {
      const csv = await unwrap(
        api.GET("/admin/v1/products/export", {
          params: { header: tenantHeader(), query: { format: format() } },
          parseAs: "blob",
        }),
      );
      download(csv, "text/csv;charset=utf-8", "products.csv");
    } catch (err) {
      showToast({ title: errorMessage(err), tone: "error", closeLabel: t("common.close") });
    } finally {
      setBusy(false);
    }
  };
  return (
    <div class="flex flex-col gap-2">
      <p class="text-sm text-muted-foreground">
        {t("data.products.purpose")}{" "}
        <A class={linkClass} href="/products">
          {t("products.title")}
        </A>
        .
      </p>
      <div class="flex flex-wrap items-end gap-2">
        <SelectField
          class="min-w-60"
          label={t("data.products.format")}
          value={format()}
          options={[
            { value: "semicolon", label: t("data.products.semicolon") },
            { value: "comma", label: t("data.products.comma") },
          ]}
          onChange={(v) => setFormat(v === "comma" ? "comma" : "semicolon")}
        />
        <Button icon="download" loading={busy()} onClick={() => void save()}>
          {t("data.products.download")}
        </Button>
      </div>
      <p class="text-sm text-muted-foreground">{t("data.products.notInFile")}</p>
      <p class="text-sm text-muted-foreground">{t("data.products.shopifyHint")}</p>
      <p class="text-sm text-muted-foreground">{t("data.products.woocommerceHint")}</p>
    </div>
  );
}

export function ProductNotes(props: { report: Report }) {
  const stockSetRows = () => (props.report.records ? (props.report.counts.stock_set ?? 0) : 0);
  const newProducts = () => props.report.counts.new_products ?? 0;
  const firstNewProducts = () => props.report.new_products ?? [];
  const untracked = () => props.report.counts.untracked ?? 0;
  return (
    <>
      <Show when={props.report.shopify}>
        {(file) => (
          <Alert tone="info" title={t("data.products.shopifyTitle")}>
            <p>
              {t("data.products.foreignPrices", {
                market: file().price_market,
                currency: file().currency,
              })}
            </p>
            <Show when={untracked()}>
              <p class="mt-2">{plural("data.products.untracked", untracked())}</p>
            </Show>
          </Alert>
        )}
      </Show>
      <Show when={props.report.woocommerce}>
        {(file) => (
          <Alert tone="info" title={t("data.products.woocommerceTitle")}>
            <p>
              {t("data.products.foreignPrices", {
                market: file().price_market,
                currency: file().currency,
              })}
            </p>
            <Show when={untracked()}>
              <p class="mt-2">{plural("data.products.woocommerceUntracked", untracked())}</p>
            </Show>
          </Alert>
        )}
      </Show>
      <Show when={newProducts()}>
        <Alert tone="warning" title={plural("data.products.newProducts", newProducts())}>
          <ul class="list-disc ps-4">
            <For each={firstNewProducts()}>
              {(p) => (
                <li class="wrap-anywhere">
                  {p.title} <span class="font-mono text-xs">{p.sku}</span>
                </li>
              )}
            </For>
            <Show when={newProducts() > firstNewProducts().length}>
              <li>{t("data.products.andMore")}</li>
            </Show>
          </ul>
          <p class="mt-2">{t("data.products.newProductsHint")}</p>
        </Alert>
      </Show>
      <Show when={props.report.ignored?.length}>
        <Alert tone="warning">
          {t("data.products.ignored", { columns: props.report.ignored?.join(", ") ?? "" })}
        </Alert>
      </Show>
      <Show when={stockSetRows()}>
        <Alert tone="warning">{plural("data.products.stockSet", stockSetRows())}</Alert>
      </Show>
    </>
  );
}

const notInProductColumn = (row: Schemas["RowChange"]) =>
  row.created ? row.fields.filter((f) => f.field !== "title" && f.field !== "sku") : row.fields;

export function ProductChanges(props: { report: Report }) {
  const markets = useMarkets();
  const value = (field: string, v: string) => shownValue(field, v, markets.data?.items ?? []);
  return (
    <Card
      padding="none"
      labelledBy="product-changes"
      title={t("data.products.changes")}
      description={t("data.products.changesDesc")}
    >
      <table class={tableClass} aria-labelledby="product-changes">
        <thead>
          <tr>
            <Th class="hidden @2xl:table-cell">{t("data.line")}</Th>
            <Th>{t("data.products.product")}</Th>
            <Th>{t("data.products.change")}</Th>
          </tr>
        </thead>
        <tbody>
          <For each={props.report.changes}>
            {(row) => (
              <tr class="[&>td]:align-top">
                <td class={`${tdClass} figures hidden @2xl:table-cell`}>{row.line}</td>
                <td class={`${tdClass} wrap-anywhere`}>
                  <span class="font-semibold text-heading">{row.title}</span>
                  <p class="font-mono text-xs text-muted-foreground">{row.sku}</p>
                  <Show when={row.created}>
                    <Badge tone="info">{t("data.products.newVariant")}</Badge>
                  </Show>
                </td>
                <td class={`${tdClass} wrap-anywhere`}>
                  <ul class="flex flex-col gap-1">
                    <For each={notInProductColumn(row)}>
                      {(f) => (
                        <li>
                          <span class="text-muted-foreground">
                            {productFieldLabel(f.field, markets.data?.items ?? [])}:{" "}
                          </span>
                          <span class="font-semibold text-heading">
                            {f.old
                              ? t("data.products.to", { value: value(f.field, f.new) })
                              : value(f.field, f.new)}
                          </span>
                          <Show when={f.old}>
                            {" "}
                            <span class="text-muted-foreground">
                              ({t("data.products.was", { old: value(f.field, f.old) })})
                            </span>
                          </Show>
                        </li>
                      )}
                    </For>
                  </ul>
                </td>
              </tr>
            )}
          </For>
        </tbody>
      </table>
    </Card>
  );
}
