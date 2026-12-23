import type { Schemas } from "./api.ts";

export interface StockChange {
  body: Pick<Schemas["Adjustment"], "delta" | "on_hand">;
  after: number;
}

/** What a typed stock number means: "35" is the counted stock, "+5" and "-3" change it. */
export function stockChange(text: string, onHand: number): StockChange | undefined {
  const s = text.trim().replace("−", "-");
  const n = Number(s);
  if (!/^[+-]?\d+$/.test(s) || !Number.isSafeInteger(n)) return undefined;
  return /^[+-]/.test(s)
    ? { body: { delta: n }, after: onHand + n }
    : { body: { on_hand: n }, after: n };
}
