import type { Schemas } from "./api.ts";
import { parseMoney } from "./money.ts";

type KnownPrice = Pick<Schemas["VariantPrice"], "amount_minor" | "compare_at_minor">;
export type KnownPrices = Record<string, KnownPrice | undefined>;
export type TypedAmounts = Record<string, string>;
export type PriceProblem = "unreadable" | "not_below_before";

const isUnchanged = (text: string, known: KnownPrice | undefined) =>
  text.trim() === "" || (known !== undefined && parseMoney(text) === known.amount_minor);

export function priceChanges(
  typed: TypedAmounts,
  known: KnownPrices,
): { items: Schemas["PriceItem"][]; problems: Record<string, PriceProblem> } {
  const items: Schemas["PriceItem"][] = [];
  const problems: Record<string, PriceProblem> = {};
  for (const [variant_id, text] of Object.entries(typed)) {
    if (isUnchanged(text, known[variant_id])) continue;
    const amount_minor = parseMoney(text);
    const before = known[variant_id]?.compare_at_minor;
    if (amount_minor === null) problems[variant_id] = "unreadable";
    else if (before != null && amount_minor >= before) problems[variant_id] = "not_below_before";
    else items.push({ variant_id, amount_minor });
  }
  return { items, problems };
}

export function withoutUnchanged(
  typed: TypedAmounts,
  known: KnownPrices,
  isBeingEdited: (variant: string) => boolean = () => false,
): TypedAmounts {
  return Object.fromEntries(
    Object.entries(typed).filter(
      ([id, text]) => isBeingEdited(id) || !isUnchanged(text, known[id]),
    ),
  );
}

export function sharedText(texts: readonly string[]): string | undefined {
  const [first = "", ...rest] = texts;
  const value = (text: string) => parseMoney(text) ?? text.trim();
  return rest.every((text) => value(text) === value(first)) ? first : undefined;
}
