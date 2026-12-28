export function pluralForm(count: number, locale: string): "one" | "few" | "other" {
  const form = new Intl.PluralRules(locale).select(count);
  return form === "one" || form === "few" ? form : "other";
}
