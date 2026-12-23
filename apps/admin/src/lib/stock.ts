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
