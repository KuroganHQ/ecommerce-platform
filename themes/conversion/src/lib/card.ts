import type { ProductCard, ShopModel } from "@platform/storefront-sdk/types";
import { pricesAreWide } from "./theme";

export interface CardProps {
  product: ProductCard;
  shop: ShopModel;
  /** Above-the-fold cards load eagerly; only the LCP card gets fetchpriority=high. */
  eager?: boolean;
  priority?: boolean;
  /** The slot's `sizes` when the card is not in a standard grid (lib/images.ts). */
  sizes?: string;
  /** Rendered wider than a grid card (home spotlight): keep the 960/1280 w candidates. */
  wide?: boolean;
  photoRail?: boolean;
}

export const isLong = (price: string) => price.length > (pricesAreWide ? 9 : 11);

/** A18: a reduction (badge, strikethrough, %) only with the page model's reference price. */
export const reduction = (p: ProductCard) =>
  p.reference_price && p.discount_percent
    ? { reduced: p.discount_percent, before: p.reference_price.formatted }
    : { reduced: null, before: "" };
