import type { ListingPage, ShopModel } from "@platform/storefront-sdk/types";

export interface ListingProps {
  page: ListingPage;
  shop: ShopModel;
  /** The form action (the listing's own path, locale prefix included). */
  action: string;
}

/** Classes of the filters from 48rem on; below it they are a sheet in every listing. */
export interface FacetLook {
  sheet: string;
  title: string;
  list: string;
  facet: string;
  values: string;
  /** Every filter is open and cannot be closed. */
  open?: boolean;
}

/** The chosen filter values and the address of the listing without them. */
export function filtersOf(page: ListingPage, action: string) {
  return {
    selected: page.facets.flatMap((f) =>
      f.values.filter((v) => v.selected).map((v) => ({ ...v, facet: f.label })),
    ),
    clearHref: page.category
      ? (page.breadcrumbs.at(-1)?.href ?? action)
      : `${action}?${new URLSearchParams({ q: page.query ?? "" })}`,
  };
}

export type Filters = ReturnType<typeof filtersOf>;
