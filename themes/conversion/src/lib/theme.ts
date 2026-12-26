import active from "../theme/active.json";

export interface Variants {
  header: "bar" | "centered";
  card: "price" | "quiet";
  gallery: "strip" | "stack";
  home: "panels" | "editorial";
  listing: "sidebar" | "wide";
}

export const variants = active.variants as Variants;

const HEADER_ON_PHONES = { bar: undefined, centered: "65px" }[variants.header];

export const style =
  Object.entries({ ...active.style, "header-on-phones": HEADER_ON_PHONES })
    .flatMap(([name, value]) => (value ? `--${name}:${value}` : []))
    .join(";") || undefined;
