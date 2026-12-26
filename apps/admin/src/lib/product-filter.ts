import type { Schemas } from "./api.ts";

type Filter<Body> = { [K in keyof Body]?: Exclude<Body[K], null> };
export type ProductFilter = Filter<Schemas["ProductFilter"]>;
export type LevelFilter = Filter<Schemas["LevelFilter"]>;
export type Change<F> = (change: { [K in keyof F]?: F[K] | undefined }) => void;

export const STATUSES: readonly Schemas["ProductStatus"][] = ["draft", "active", "archived"];
export const STOCK_LEVELS: readonly Schemas["StockFilter"][] = ["out", "low", "enough"];
const MAX_VALUES = 50;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export type Params = Record<string, string | string[] | undefined>;

function reader(params: Params) {
  const text = (key: string) => [params[key] ?? []].flat()[0] || undefined;
  const several = (key: string, valid: (v: string) => boolean) => {
    const found = new Set([params[key] ?? []].flat().filter(valid));
    return found.size ? [...found].slice(0, MAX_VALUES) : undefined;
  };
  return {
    text,
    several,
    id: (key: string) => {
      const v = text(key);
      return v && UUID.test(v) ? v : undefined;
    },
    ids: (key: string) => several(key, (v) => UUID.test(v)),
    known: <T extends string>(key: string, values: readonly T[]) =>
      several(key, (v) => values.some((value) => value === v)) as T[] | undefined,
    minor: (key: string) => {
      const v = text(key);
      return v && /^\d{1,15}$/.test(v) ? Number(v) : undefined;
    },
    yesNo: (key: string) => ({ true: true, false: false })[text(key) ?? ""],
  };
}

const present = <T extends object>(filter: T) =>
  Object.fromEntries(Object.entries(filter).filter(([, v]) => v !== undefined));

export function productFilter(params: Params): ProductFilter {
  const read = reader(params);
  const market_id = read.id("market_id");
  const [price_min, price_max] = [read.minor("price_min"), read.minor("price_max")];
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
