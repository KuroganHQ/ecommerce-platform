import type { ListingPage, ShopModel } from "@platform/storefront-sdk/types";

export interface ListingProps {
  page: ListingPage;
  shop: ShopModel;
  /** The form action (the listing's own path, locale prefix included). */
  action: string;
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
