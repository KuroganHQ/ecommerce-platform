import type { Schemas } from "./api.ts";
import { parseMoney } from "./money.ts";

export type KnownPrice = Pick<Schemas["VariantPrice"], "amount_minor" | "compare_at_minor">;

export type TypedAmounts = Record<string, string>;

export function priceChanges(
  typed: TypedAmounts,
  known: Record<string, KnownPrice | undefined>,
): { items: Schemas["PriceItem"][]; invalid: string[] } {
  const items: Schemas["PriceItem"][] = [];
  const invalid: string[] = [];
  for (const [variant_id, text] of Object.entries(typed)) {
    if (text.trim() === "") continue;
    const amount_minor = parseMoney(text);
    const current = known[variant_id];
    if (amount_minor === null) invalid.push(variant_id);
    else if (amount_minor !== current?.amount_minor)
      items.push({
        variant_id,
        amount_minor,
        compare_at_minor: current?.compare_at_minor ?? null,
      });
  }
  return { items, invalid };
}

export function sharedText(texts: readonly string[]): string | undefined {
  const [first = "", ...rest] = texts;
  const value = (text: string) => parseMoney(text) ?? text.trim();
  return rest.every((text) => value(text) === value(first)) ? first : undefined;
}
