import { createSignal } from "solid-js";
import type { TypedPrices } from "../components/ProductPrices.tsx";
import type { TypedStock } from "../components/StockEdit.tsx";

export interface Leftover {
  id: string;
  prices: TypedPrices;
  stock: TypedStock;
  priceError?: string;
  stockError?: string;
}

export const [leftover, setLeftover] = createSignal<Leftover>();
