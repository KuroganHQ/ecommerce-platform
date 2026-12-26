import type { ProductDetail, ShopModel } from "@platform/storefront-sdk/types";

/**
 * The top of the product page. Slots: `intro` (name, rating, short description), `buy` (price,
 * choice, button, delivery) and `more` (watch form, returns).
 */
export interface ProductTopProps {
  product: ProductDetail;
  shop: ShopModel;
}

/** Product gallery: full width on phones, 7/12 of the container from 48rem. */
export const GALLERY_SIZES =
  "(min-width: 80rem) 43rem, (min-width: 48rem) 55vw, calc(100vw - 2rem)";

/** Gallery thumbnails (5 rem from 48rem; hidden on phones). */
export const THUMB_SIZES = "5rem";
