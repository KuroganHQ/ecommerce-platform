import active from "../theme/active.json";

export interface Variants {
  header: "bar" | "centered" | "search";
  card: "price" | "quiet" | "facts" | "tag";
  gallery: "strip" | "stack" | "rail";
  home: "panels" | "editorial" | "shelves" | "poster";
  listing: "sidebar" | "wide" | "dense";
}

export const variants = active.variants as Variants;

export const pricesAreWide = "price-advance" in active.style;

const HEADER_ON_PHONES = { bar: undefined, centered: "65px", search: "60px" }[variants.header];

export const style =
  Object.entries({ ...active.style, "header-on-phones": HEADER_ON_PHONES })
    .flatMap(([name, value]) => (value ? `--${name}:${value}` : []))
    .join(";") || undefined;
