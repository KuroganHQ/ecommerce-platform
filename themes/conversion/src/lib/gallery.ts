import type { ProductDetail, ShopModel } from "@platform/storefront-sdk/types";

/**
 * The top of the product page. Slots: `intro` (name, rating, short description), `buy` (price,
 * choice, button, delivery) and `more` (watch form, returns).
 */
export interface ProductTopProps {
  product: ProductDetail;
  shop: ShopModel;
}
