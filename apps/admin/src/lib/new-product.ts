import { createSignal } from "solid-js";
import type { TypedStock } from "../components/StockEdit.tsx";
import type { TypedPrices } from "./prices.ts";

export interface Leftover {
  id: string;
  prices: TypedPrices;
  stock: TypedStock;
  priceError?: string;
  stockError?: string;
}

export const [leftover, setLeftover] = createSignal<Leftover>();
