import { createSignal } from "solid-js";
import type { TypedPrices } from "../components/ProductPrices.tsx";
import type { TypedStock } from "../components/StockEdit.tsx";

/** What a new product still lacks because saving it failed after the product was created. */
export interface Leftover {
  id: string;
  prices: TypedPrices;
  stock: TypedStock;
  /** The reasons, as shown. */
  priceError?: string;
  stockError?: string;
}

/** Handed from the New product page to the product's own page. */
export const [leftover, setLeftover] = createSignal<Leftover>();
