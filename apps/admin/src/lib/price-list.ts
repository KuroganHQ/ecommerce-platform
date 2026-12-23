import type { Schemas } from "./api.ts";
import { parseMoney } from "./money.ts";

type KnownPrice = Pick<Schemas["VariantPrice"], "amount_minor" | "compare_at_minor">;
export type KnownPrices = Record<string, KnownPrice | undefined>;
interface TypedAmount {
  text: string;
  whenTypingBegan?: number;
}
export type TypedAmounts = Record<string, TypedAmount>;
export type PriceProblem = "unreadable" | "not_below_before";

const isUnchanged = ({ text, whenTypingBegan }: TypedAmount, known: KnownPrice | undefined) => {
  const amount = parseMoney(text);
  return (
    text.trim() === "" ||
    (amount !== null && [whenTypingBegan, known?.amount_minor].includes(amount))
  );
};

export function typeAmount(
  typed: TypedAmounts,
  variants: readonly string[],
  text: string,
  known: KnownPrices,
): TypedAmounts {
  const draft = (id: string): TypedAmount => ({
    text,
    whenTypingBegan: typed[id] ? typed[id].whenTypingBegan : known[id]?.amount_minor,
  });
  return { ...typed, ...Object.fromEntries(variants.map((id) => [id, draft(id)])) };
}

export function priceChanges(
  typed: TypedAmounts,
  known: KnownPrices,
): { items: Schemas["PriceItem"][]; problems: Record<string, PriceProblem> } {
  const items: Schemas["PriceItem"][] = [];
  const problems: Record<string, PriceProblem> = {};
  for (const [variant_id, amount] of Object.entries(typed)) {
    if (isUnchanged(amount, known[variant_id])) continue;
    const amount_minor = parseMoney(amount.text);
    const before = known[variant_id]?.compare_at_minor;
    if (amount_minor === null) problems[variant_id] = "unreadable";
    else if (before != null && amount_minor >= before) problems[variant_id] = "not_below_before";
    else items.push({ variant_id, amount_minor });
  }
  return { items, problems };
}

export function withoutUnchanged(
  typed: TypedAmounts,
  variants: readonly string[],
  known: KnownPrices,
): TypedAmounts {
  return Object.fromEntries(
    Object.entries(typed).filter(
      ([id, amount]) => !variants.includes(id) || !isUnchanged(amount, known[id]),
    ),
  );
}

export function sharedText(texts: readonly string[]): string | undefined {
  const [first = "", ...rest] = texts;
  const value = (text: string) => parseMoney(text) ?? text.trim();
  return rest.every((text) => value(text) === value(first)) ? first : undefined;
}
