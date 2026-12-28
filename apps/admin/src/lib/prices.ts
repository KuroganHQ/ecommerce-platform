import type { Schemas } from "./api.ts";
import { minorToInput, parseMoney } from "./money.ts";

export interface PriceFields {
  price: string;
  compareAt: string;
}

export type TypedPrices = Record<string, Partial<PriceFields> | undefined>;
export type StoredPrice = Pick<Schemas["PriceItem"], "amount_minor" | "compare_at_minor">;

export const priceKey = (listId: string, variantId: string) => `${listId}/${variantId}`;

export interface PriceProblem {
  list: string;
  variant: string;
  field: keyof PriceFields;
  code: "invalid_price" | "price_cleared";
}

/** A typed price that is not saved, with the reason to show at its field. */
export type PriceRefusal = Omit<PriceProblem, "code"> & { message: string };

export interface PriceChanges {
  changes: { list: string; items: Schemas["PriceItem"][] }[];
  problems: PriceProblem[];
}

/** The typed fields that differ from the stored amounts, as typed: good, half typed or cleared. */
export function typedFields(
  typed: Partial<PriceFields> | undefined,
  now: StoredPrice | undefined,
): [keyof PriceFields, string][] {
  const stored = { price: now?.amount_minor, compareAt: now?.compare_at_minor ?? undefined };
  return (["price", "compareAt"] as const).flatMap((field) => {
    const text = typed?.[field]?.trim() ?? minorToInput(stored[field]);
    const amount = text === "" ? undefined : parseMoney(text);
    return amount === stored[field] ? [] : [[field, text]];
  });
}

export function priceChanges(
  typed: TypedPrices,
  lists: readonly string[],
  variants: readonly string[],
  stored: (list: string, variant: string) => StoredPrice | undefined,
): PriceChanges {
  const changes: PriceChanges["changes"] = [];
  const problems: PriceProblem[] = [];
  for (const list of lists) {
    const items: Schemas["PriceItem"][] = [];
    for (const variant of variants) {
      const fields = typed[priceKey(list, variant)];
      if (!fields) continue;
      const now = stored(list, variant);
      const price = (fields.price ?? minorToInput(now?.amount_minor)).trim();
      const compareAt = (fields.compareAt ?? minorToInput(now?.compare_at_minor)).trim();
      const refuse = (field: keyof PriceFields, code: PriceProblem["code"]) =>
        problems.push({ list, variant, field, code });
      if (price === "") {
        if (now) refuse("price", "price_cleared");
        else if (compareAt !== "") refuse("price", "invalid_price");
        continue;
      }
      const amount = parseMoney(price);
      if (amount === null) {
        refuse("price", "invalid_price");
        continue;
      }
      const compare = compareAt === "" ? null : parseMoney(compareAt);
      if (compareAt !== "" && compare === null) {
        refuse("compareAt", "invalid_price");
        continue;
      }
      if (now?.amount_minor === amount && (now.compare_at_minor ?? null) === compare) continue;
      items.push({ variant_id: variant, amount_minor: amount, compare_at_minor: compare });
    }
    if (items.length > 0) changes.push({ list, items });
  }
  return { changes, problems };
}
