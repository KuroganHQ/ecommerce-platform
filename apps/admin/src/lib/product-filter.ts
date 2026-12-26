import type { Schemas } from "./api.ts";
import { type Filter, type Params, present, reader } from "./filter-params.ts";

export type ProductFilter = Filter<Schemas["ProductFilter"]>;
export type LevelFilter = Filter<Schemas["LevelFilter"]>;

export const STATUSES: readonly Schemas["ProductStatus"][] = ["draft", "active", "archived"];
export const STOCK_LEVELS: readonly Schemas["StockFilter"][] = ["out", "low", "enough"];
export function productFilter(params: Params): ProductFilter {
  const read = reader(params);
  const market_id = read.id("market_id");
  const [price_min, price_max] = [read.whole("price_min"), read.whole("price_max")];
  const bounded = price_min !== undefined || price_max !== undefined;
  return present({
    q: read.text("q"),
    status: read.known("status", STATUSES),
    category_id: read.ids("category"),
    brand: read.several("brand", Boolean),
    stock: read.known("stock", STOCK_LEVELS),
    allow_backorder: read.yesNo("allow_backorder"),
    missing_picture: read.yesNo("missing_picture") || undefined,
    ...(market_id && bounded && { market_id, price_min, price_max }),
  });
}

export function productParams(change: { [K in keyof ProductFilter]?: ProductFilter[K] }) {
  const { category_id, ...rest } = change;
  return "category_id" in change ? { ...rest, category: category_id } : rest;
}

const toRestock = { status: ["active"], allow_backorder: false } satisfies ProductFilter;
const VIEW_FILTERS = {
  all: { status: undefined, stock: undefined, allow_backorder: undefined },
  low: { ...toRestock, stock: ["low"] },
  out: { ...toRestock, stock: ["out"] },
} satisfies Record<string, { [K in keyof ProductFilter]: ProductFilter[K] | undefined }>;

export type ProductView = keyof typeof VIEW_FILTERS;
export const PRODUCT_VIEWS: readonly ProductView[] = ["all", "low", "out"];

export const productViewParams = (view: ProductView) => VIEW_FILTERS[view];

export function productView(filter: ProductFilter): ProductView {
  const holds = (view: ProductView) =>
    Object.entries(VIEW_FILTERS[view]).every(
      ([key, value]) => String(filter[key as keyof ProductFilter]) === String(value),
    );
  return PRODUCT_VIEWS.find((view) => view !== "all" && holds(view)) ?? "all";
}

export function levelFilter(params: Params): LevelFilter {
  const read = reader(params);
  return present({
    product_id: read.id("product"),
    q: read.text("q"),
    state: read.known("state", STOCK_LEVELS),
    allow_backorder: read.yesNo("allow_backorder"),
  });
}
