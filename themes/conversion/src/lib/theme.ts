import active from "../theme/active.json";

export interface Variants {
  header: "bar";
  card: "price";
  gallery: "strip";
  home: "panels";
  listing: "sidebar";
}

export const variants = active.variants as Variants;

export const style =
  Object.entries(active.style)
    .map(([name, value]) => `--${name}:${value}`)
    .join(";") || undefined;
