import type { Schemas } from "./api.ts";

export interface StockChange {
  body: Pick<Schemas["Adjustment"], "delta" | "on_hand">;
  after: number;
}

export function stockChange(text: string, onHand: number): StockChange | undefined {
  const s = text.trim().replace("−", "-");
  const n = Number(s);
  if (!/^[+-]?\d+$/.test(s) || !Number.isSafeInteger(n)) return undefined;
  return /^[+-]/.test(s)
    ? { body: { delta: n }, after: onHand + n }
    : { body: { on_hand: n }, after: n };
}

export const STOCK_REASONS = ["count", "delivery", "loss", "other"] as const;
export type StockReason = (typeof STOCK_REASONS)[number];

export function usualReason(text: string): StockReason {
  const sign = text.trim().charAt(0);
  if (sign === "+") return "delivery";
  return sign === "-" || sign === "−" ? "loss" : "count";
}
