/**
 * The product editor's working copy and its mapping to the Admin API product document
 * (`ProductInput`). Pure functions: unit tested, no Solid or network.
 */
import type { components } from "@platform/admin-client";

type S = components["schemas"];
export type Product = S["Product"];
export type ProductInput = S["ProductInput"];
export type ProductOption = S["ProductOption"];
export type ProductMedia = S["ProductMedia"];
export type ParameterValue = S["ParameterValue"];
export type Gpsr = S["Gpsr"];
export type GpsrParty = S["GpsrParty"];
export type UnitMeasure = S["UnitMeasure"];
export type ProductStatus = S["ProductStatus"];
export type I18n = Record<string, string>;

/** Content locales the admin edits (spec: cs/sk/en). */
export const CONTENT_LOCALES = ["cs", "sk", "en"] as const;
export type ContentLocale = (typeof CONTENT_LOCALES)[number];

export function altTextLocales(marketLocales: readonly string[], alt: I18n): string[] {
  const content: readonly string[] = CONTENT_LOCALES;
  const extra = new Set(
    [...marketLocales, ...Object.keys(alt)].filter((l) => !content.includes(l)),
  );
  return [...content, ...[...extra].sort()];
}

export interface TranslationDraft {
  name: string;
  slug: string;
  short_description: string;
  description_html: string;
  seo_title: string;
  seo_description: string;
}

/**
 * `key` is the identity of an option, a value or a variant while the form is open: the stored
 * code or id, or a random one until the product is saved. It never follows what is typed.
 */
export interface OptionDraft extends Omit<ProductOption, "code" | "values"> {
  key: string;
  values: (Omit<ProductOption["values"][number], "code"> & { key: string })[];
}

export interface VariantDraft {
  key: string;
  /** Empty: made from the product name and the options when the product is saved. */
  sku: string;
  ean: string;
  weight_g: string;
  /** Option key -> value key. */
  values: Record<string, string>;
  is_default: boolean;
}

/** `variant` is a variant's key; without it the picture or value is for the whole product. */
type OfVariant<T> = Omit<T, "variant_sku"> & { variant?: string | null };
export type MediaDraft = OfVariant<ProductMedia>;
export type ParameterDraft = OfVariant<ParameterValue>;

export const newKey = () => `new:${crypto.randomUUID()}`;
export const isNew = (key: string) => key.startsWith("new:");

export interface PartyDraft {
  name: string;
  address: string;
  email: string;
  url: string;
  phone: string;
}

export interface ProductDraft {
  status: ProductStatus;
  brand: string;
  translations: Record<ContentLocale, TranslationDraft>;
  options: OptionDraft[];
  variants: VariantDraft[];
  category_ids: string[];
  parameters: ParameterDraft[];
  media: MediaDraft[];
  manufacturer: PartyDraft;
  eu_responsible_person: PartyDraft;
  safety_info: Record<ContentLocale, string>;
  warnings: Record<ContentLocale, string>;
  unit_measure: UnitMeasure | "";
  unit_quantity: string;
  /** Country (ISO alpha-2) -> tax category code; absent = standard. */
  tax_categories: Record<string, string>;
  google_category: string;
  heureka_category: string;
}

const emptyTranslation = (): TranslationDraft => ({
  name: "",
  slug: "",
  short_description: "",
  description_html: "",
  seo_title: "",
  seo_description: "",
});

const emptyParty = (): PartyDraft => ({ name: "", address: "", email: "", url: "", phone: "" });

const perLocale = <T>(make: (l: ContentLocale) => T): Record<ContentLocale, T> => ({
  cs: make("cs"),
  sk: make("sk"),
  en: make("en"),
});

export function emptyDraft(): ProductDraft {
  return {
    status: "draft",
    brand: "",
    translations: perLocale(emptyTranslation),
    options: [],
    variants: [],
    category_ids: [],
    parameters: [],
    media: [],
    manufacturer: emptyParty(),
    eu_responsible_person: emptyParty(),
    safety_info: perLocale(() => ""),
    warnings: perLocale(() => ""),
    unit_measure: "",
    unit_quantity: "",
    tax_categories: {},
    google_category: "",
    heureka_category: "",
  };
}

const party = (p: GpsrParty | null | undefined): PartyDraft => ({
  name: p?.name ?? "",
  address: p?.address ?? "",
  email: p?.email ?? "",
  url: p?.url ?? "",
  phone: p?.phone ?? "",
});

export function draftFromProduct(p: Product): ProductDraft {
  const translations = perLocale((l) => {
    const t = p.translations.find((x) => x.locale === l);
    return t
      ? {
          name: t.name,
          slug: t.slug,
          short_description: t.short_description ?? "",
          description_html: t.description_html ?? "",
          seo_title: t.seo_title ?? "",
          seo_description: t.seo_description ?? "",
        }
      : emptyTranslation();
  });
  const keyed = <T extends { variant_sku?: string | null }>({ variant_sku, ...item }: T) => ({
    ...item,
    variant: p.variants.find((v) => v.sku === variant_sku)?.id ?? null,
  });
  return {
    status: p.status,
    brand: p.brand ?? "",
    translations,
    options: p.options.map(({ code, values, ...o }) => ({
      ...o,
      key: code,
      values: values.map(({ code, ...v }) => ({ ...v, key: code })),
    })),
    variants: p.variants.map((v) => ({
      key: v.id,
      sku: v.sku,
      ean: v.ean ?? "",
      weight_g: v.weight_g == null ? "" : String(v.weight_g),
      values: v.option_values ?? {},
      is_default: v.is_default,
    })),
    category_ids: p.category_ids,
    parameters: p.parameters.map(keyed),
    media: p.media.map(keyed),
    manufacturer: party(p.gpsr.manufacturer),
    eu_responsible_person: party(p.gpsr.eu_responsible_person),
    safety_info: perLocale((l) => p.gpsr.safety_info?.[l] ?? ""),
    warnings: perLocale((l) => p.gpsr.warnings?.[l] ?? ""),
    unit_measure: p.unit_measure ?? "",
    unit_quantity: p.unit_quantity == null ? "" : String(p.unit_quantity),
    tax_categories: p.tax_categories,
    google_category: p.google_category ?? "",
    heureka_category: p.heureka_category ?? "",
  };
}

const opt = (s: string): string | null => (s.trim() === "" ? null : s.trim());

/** Drops blank entries: the API rejects empty translations in i18n maps. */
export function compactI18n(map: Record<string, string>): I18n {
  return Object.fromEntries(
    Object.entries(map)
      .map(([k, v]) => [k, v.trim()] as const)
      .filter(([, v]) => v !== ""),
  );
}

function partyInput(p: PartyDraft): GpsrParty | null {
  if (Object.values(p).every((v) => v.trim() === "")) return null;
  return {
    name: p.name.trim(),
    address: p.address.trim(),
    email: opt(p.email),
    url: opt(p.url),
    phone: opt(p.phone),
  };
}

/** A form value the API would reject or misread; `code` is an `errors.*` message key. */
export class DraftError extends Error {
  readonly code: string;

  constructor(code: string) {
    super(code);
    this.code = code;
  }
}

/** Number from a form field (decimal comma allowed); throws instead of sending NaN (-> null). */
function num(s: string, code: string): number {
  if (s.trim() === "") throw new DraftError(code);
  const n = Number(s.trim().replace(",", "."));
  if (!Number.isFinite(n)) throw new DraftError(code);
  return n;
}

function weight(s: string): number | null {
  if (s.trim() === "") return null;
  const n = num(s, "invalid_weight");
  if (!Number.isInteger(n) || n < 0 || n > 10_000_000) throw new DraftError("invalid_weight");
  return n;
}

/** `wanted`, numbered when it is in `taken`; the result is taken from then on. */
function unused(wanted: string, taken: Set<string>): string {
  let name = wanted;
  for (let i = 2; taken.has(name); i++) name = `${wanted}-${i}`;
  taken.add(name);
  return name;
}

type Named = { key: string; name_i18n: I18n };

/** Key -> code: a stored one stays, a new one comes from the name and is in no `stored` item. */
function codesOf(
  items: readonly Named[],
  stored: readonly { code: string }[] = [],
  fallback: string,
): Map<string, string> {
  const taken = new Set([...stored.map((s) => s.code), ...items.map((i) => i.key)]);
  const code = ({ key, name_i18n }: Named) => {
    if (!isNew(key)) return key;
    const name = CONTENT_LOCALES.map((l) => name_i18n[l]?.trim()).find(Boolean) ?? "";
    return unused(codify(name).slice(0, 60) || fallback, taken);
  };
  return new Map(items.map((item) => [item.key, code(item)]));
}

/** The options and variants with the codes and SKUs they are saved with. */
function settled(d: ProductDraft, stored?: Pick<Product, "options">) {
  const codes = codesOf(d.options, stored?.options, "option");
  const valueCodes = new Map(
    d.options.map((o) => {
      const before = stored?.options.find((s) => s.code === o.key);
      return [o.key, codesOf(o.values, before?.values, "value")];
    }),
  );
  const base = skuBase(CONTENT_LOCALES.map((l) => d.translations[l].name).find(Boolean) ?? "");
  const taken = new Set(d.variants.map((v) => v.sku.trim()));
  const variants = d.variants.map(({ key, values, ...v }) => {
    const option_values = Object.fromEntries(
      Object.entries(values).map(([o, x]) => [codes.get(o) ?? o, valueCodes.get(o)?.get(x) ?? x]),
    );
    const made = [base || "SKU", ...Object.values(option_values)].join("-").toUpperCase();
    const sku = v.sku.trim() || unused(made.slice(0, 60), taken);
    return { ...v, key, sku, option_values };
  });
  const skus = new Map(variants.map((v) => [v.key, v.sku]));
  return {
    options: d.options.map(({ key, values, name_i18n, ...o }) => ({
      ...o,
      code: codes.get(key) ?? key,
      name_i18n: compactI18n(name_i18n),
      values: values.map(({ key: value, swatch, ...v }) => ({
        ...v,
        code: valueCodes.get(key)?.get(value) ?? value,
        name_i18n: compactI18n(v.name_i18n),
        ...(swatch?.trim() ? { swatch: swatch.trim() } : {}),
      })),
    })),
    variants,
    skus,
  };
}

/** The SKU each variant is saved with, by its key. */
export const finalSkus = (d: ProductDraft, stored?: Pick<Product, "options">) =>
  settled(d, stored).skus;

/**
 * The API document for a draft; throws `DraftError` for values it cannot represent. New options
 * and values get codes that `stored` does not use.
 */
export function draftToInput(d: ProductDraft, stored?: Pick<Product, "options">): ProductInput {
  const { options, variants, skus } = settled(d, stored);
  const of = (variant?: string | null) => (variant ? { variant_sku: skus.get(variant) } : {});
  const translations = CONTENT_LOCALES.filter((l) => d.translations[l].name.trim() !== "").map(
    (locale) => {
      const t = d.translations[locale];
      return {
        locale,
        name: t.name.trim(),
        slug: t.slug.trim() || slugify(t.name),
        short_description: t.short_description.trim(),
        description_html: t.description_html,
        seo_title: opt(t.seo_title),
        seo_description: opt(t.seo_description),
      };
    },
  );
  return {
    status: d.status,
    brand: opt(d.brand),
    translations,
    options,
    variants: variants.map(({ key, ...v }) => ({
      ...v,
      ...(isNew(key) ? {} : { id: key }),
      ean: opt(v.ean),
      weight_g: weight(v.weight_g),
    })),
    category_ids: d.category_ids,
    parameters: d.parameters.map(({ variant, ...p }) => ({
      ...p,
      // Number inputs hold their text until saving.
      value: typeof p.value === "string" ? num(p.value, "invalid_parameter_value") : p.value,
      ...of(variant),
    })),
    media: d.media.map(({ variant, ...m }) => ({
      ...m,
      alt_i18n: compactI18n(m.alt_i18n ?? {}),
      ...of(variant),
    })),
    gpsr: {
      manufacturer: partyInput(d.manufacturer),
      eu_responsible_person: partyInput(d.eu_responsible_person),
      safety_info: compactI18n(d.safety_info),
      warnings: compactI18n(d.warnings),
    },
    unit_measure: d.unit_measure === "" ? null : d.unit_measure,
    unit_quantity: d.unit_quantity.trim() === "" ? null : num(d.unit_quantity, "invalid_unit"),
    tax_categories: d.tax_categories,
    google_category: opt(d.google_category),
    heureka_category: opt(d.heureka_category),
  };
}

/** URL slug: ASCII lowercase words joined by hyphens (diacritics folded: "Tričko" -> "tricko"). */
export function slugify(text: string): string {
  return text
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 200)
    .replace(/-+$/, "");
}

export function skuBase(name: string): string {
  return slugify(name).slice(0, 20).replace(/-+$/, "").toUpperCase();
}

export interface NewProductFields {
  name: string;
  locale: ContentLocale;
  status: ProductStatus;
  media: MediaDraft[];
  category_ids: string[];
}

export function newProduct(f: NewProductFields, attempt: number): ProductInput {
  const suffix = attempt > 1 ? `-${attempt}` : "";
  const slug = slugify(f.name).slice(0, 190).replace(/-+$/, "") || "product";
  const draft = emptyDraft();
  draft.translations[f.locale] = {
    ...draft.translations[f.locale],
    name: f.name,
    slug: slug + suffix,
  };
  return draftToInput({
    ...draft,
    status: f.status,
    media: f.media,
    category_ids: f.category_ids,
    variants: variantMatrix([], []).map((v) => ({ ...v, sku: skuBase(slug) + suffix })),
  });
}

/** Option/value code from a label: `[a-z0-9][a-z0-9_-]*`, at most 64 characters. */
export function codify(text: string): string {
  return slugify(text).slice(0, 64).replace(/-+$/, "");
}

/** The API's limit per product. */
export const MAX_VARIANTS = 500;

/**
 * Every combination of option values as a variant, in option order. A variant you have becomes
 * the first combination with all the values it has; when two become the same one, a stored one
 * stays, the default first. `heir` picks another partner where one side has only one: the combination a
 * product's only variant becomes, or the variant that stays when the last option goes.
 */
export function variantMatrix(
  options: readonly OptionDraft[],
  existing: readonly VariantDraft[],
  heir = -1,
): VariantDraft[] {
  // Count before materialising: a few options with many values explode combinatorially.
  const count = options.reduce((n, o) => n * o.values.length, 1);
  if (count > MAX_VARIANTS) throw new DraftError("too_many_variants");
  let combos: Record<string, string>[] = [{}];
  for (const o of options) {
    combos = combos.flatMap((c) => o.values.map((v) => ({ ...c, [o.key]: v.key })));
  }
  const kept = new Map<Record<string, string>, VariantDraft>();
  const rank = (v: VariantDraft) =>
    count === 1 && v === existing[heir] ? 4 : (isNew(v.key) ? 0 : 2) + Number(v.is_default);
  for (const v of [...existing].sort((a, b) => rank(b) - rank(a))) {
    const fitting = combos.filter((combo) =>
      options.every((o) => !(o.key in v.values) || v.values[o.key] === combo[o.key]),
    );
    const combo = (existing.length === 1 && fitting[heir]) || fitting[0];
    if (combo && !kept.has(combo)) kept.set(combo, v);
  }
  const out = combos.map((values) => ({
    ...(kept.get(values) ?? { key: newKey(), sku: "", ean: "", weight_g: "", is_default: false }),
    values,
  }));
  if (out[0] && !out.some((v) => v.is_default)) out[0].is_default = true;
  return out;
}

export function variantsMatchOptions(
  options: readonly OptionDraft[],
  variants: readonly VariantDraft[],
): boolean {
  const complete = variants.every(
    (v) =>
      Object.keys(v.values).length === options.length &&
      options.every((o) => o.values.some((x) => x.key === v.values[o.key])),
  );
  return (
    complete &&
    options.every((o) => o.values.every((x) => variants.some((v) => v.values[o.key] === x.key)))
  );
}

/** The parts of `d` that change with its variants: what was only for a removed one goes. */
export function withVariants(d: ProductDraft, variants: VariantDraft[]) {
  const gone = (key?: string | null) => !!key && !variants.some((v) => v.key === key);
  return {
    variants,
    media: d.media.map((m) => (gone(m.variant) ? { ...m, variant: null } : m)),
    parameters: d.parameters.filter((p) => !gone(p.variant)),
  };
}

export interface RemovedVariant {
  key: string;
  pictures: number;
  /** Parameter ids. */
  parameters: string[];
}

/** The variants of `d` that are not in `next`, with what goes with them. */
export function removedVariants(d: ProductDraft, next: readonly VariantDraft[]): RemovedVariant[] {
  return d.variants
    .filter((v) => !next.some((n) => n.key === v.key))
    .map(({ key }) => ({
      key,
      pictures: d.media.filter((m) => m.variant === key).length,
      parameters: d.parameters.filter((p) => p.variant === key).map((p) => p.parameter_id),
    }))
    .filter((r) => !isNew(r.key) || r.pictures > 0 || r.parameters.length > 0);
}

const CHANGE_PARTS = {
  texts: ["translations"],
  media: ["media"],
  variants: ["options", "variants"],
  status: ["status"],
  categories: ["category_ids"],
  brand: ["brand"],
  parameters: ["parameters"],
  pricing: ["unit_measure", "unit_quantity", "tax_categories"],
  compliance: ["manufacturer", "eu_responsible_person", "safety_info", "warnings"],
  feeds: ["google_category", "heureka_category"],
} as const satisfies Record<string, readonly (keyof ProductDraft)[]>;
export type ChangedPart = keyof typeof CHANGE_PARTS;

function canonical(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonical);
  if (!isRecord(value)) return value;
  return Object.entries(value)
    .filter(([, v]) => v !== "" && v !== null && v !== undefined)
    .sort(([a], [b]) => (a < b ? -1 : 1))
    .map(([k, v]) => [k, canonical(v)]);
}

export function changedParts(saved: ProductDraft, draft: ProductDraft): ChangedPart[] {
  return (Object.keys(CHANGE_PARTS) as ChangedPart[]).filter((part) =>
    CHANGE_PARTS[part].some((key) => !same(canonical(saved[key]), canonical(draft[key]))),
  );
}

export type EditorPart =
  | "prices"
  | "content"
  | "media"
  | "variants"
  | "seo"
  | "parameters"
  | "pricing"
  | "compliance"
  | "feeds";

const ERROR_PARTS: Record<string, EditorPart> = {
  invalid_translation: "content",
  invalid_media: "media",
  invalid_options: "variants",
  invalid_variants: "variants",
  invalid_sku: "variants",
  invalid_ean: "variants",
  invalid_weight: "variants",
  sku_taken: "variants",
  variant_options_taken: "variants",
  invalid_slug: "seo",
  slug_taken: "seo",
  invalid_parameters: "parameters",
  invalid_parameter_value: "parameters",
  invalid_unit: "pricing",
  invalid_tax_category: "pricing",
  invalid_gpsr: "compliance",
  invalid_category_path: "feeds",
};

export function errorPart(code: string): EditorPart | undefined {
  return ERROR_PARTS[code];
}

/** GTIN-8/12/13/14 check digit (mirrors the API's validation for inline feedback). */
export function eanValid(ean: string): boolean {
  if (!/^(\d{8}|\d{12}|\d{13}|\d{14})$/.test(ean)) return false;
  const digits = [...ean].map(Number);
  const check = digits.pop() as number;
  const sum = digits.reverse().reduce((acc, d, i) => acc + d * (i % 2 === 0 ? 3 : 1), 0);
  return (10 - (sum % 10)) % 10 === check;
}

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

function keep<T>(loaded: T | undefined, mine: T, stored: T): T {
  if (same(mine, loaded)) return stored;
  if (!isRecord(mine) || !isRecord(stored)) return mine;
  const before: Record<string, unknown> = isRecord(loaded) ? loaded : {};
  const keys = new Set([...Object.keys(mine), ...Object.keys(stored)]);
  return Object.fromEntries(
    [...keys]
      .map((key) => [key, keep(before[key], mine[key], stored[key])])
      .filter(([, value]) => value !== undefined),
  ) as T;
}

function keepItems<T>(loaded: T[], mine: T[], stored: T[], id: (item: T) => string): T[] {
  const find = (items: T[], item: T) => items.find((other) => id(other) === id(item));
  const kept = mine.flatMap((item) => {
    const before = find(loaded, item);
    const now = find(stored, item);
    if (now === undefined) return same(item, before) ? [] : [item];
    return [keep(before, item, now)];
  });
  const added = stored.filter((item) => !find(loaded, item) && !find(mine, item));
  return [...kept, ...added];
}

/** The person's draft with what a bulk change wrote since `loaded` into fields they left alone. */
export function keepBulkChanges(
  loaded: ProductDraft,
  mine: ProductDraft,
  stored: ProductDraft,
): ProductDraft {
  const texts = (d: ProductDraft, l: ContentLocale) => {
    const { short_description, seo_title, seo_description } = d.translations[l];
    return { short_description, seo_title, seo_description };
  };
  return {
    ...mine,
    status: keep(loaded.status, mine.status, stored.status),
    brand: keep(loaded.brand, mine.brand, stored.brand),
    translations: perLocale((l) => ({
      ...mine.translations[l],
      ...keep(
        texts(loaded, l),
        texts(mine, l),
        texts(stored.translations[l].name ? stored : mine, l),
      ),
    })),
    category_ids: keepItems(loaded.category_ids, mine.category_ids, stored.category_ids, (c) => c),
    parameters: keepItems(
      loaded.parameters,
      mine.parameters,
      [...stored.parameters.filter((p) => !p.variant), ...mine.parameters.filter((p) => p.variant)],
      (p) => `${p.parameter_id}/${p.variant ?? ""}`,
    ),
  };
}

/** What the save of `sent` stored, with what was typed in `mine` since then. */
export function keepTyped(sent: ProductDraft, mine: ProductDraft, saved: Product): ProductDraft {
  const keys = new Map<string, string | undefined>();
  sent.options.forEach((o, i) => {
    keys.set(o.key, saved.options[i]?.code);
    o.values.forEach((v, j) => {
      keys.set(v.key, saved.options[i]?.values[j]?.code);
    });
  });
  sent.variants.forEach((v, i) => {
    keys.set(v.key, saved.variants[i]?.id);
  });
  const renamed = (d: ProductDraft): ProductDraft =>
    JSON.parse(JSON.stringify(d).replace(/new:[0-9a-f-]{36}/g, (key) => keys.get(key) ?? key));
  const [before, now, stored] = [renamed(sent), renamed(mine), draftFromProduct(saved)];
  return {
    ...keep(before, now, stored),
    variants: keepItems(before.variants, now.variants, stored.variants, (v) => v.key),
  };
}

export function fillAltTextsLeftBlank(
  draft: ProductMedia[],
  loaded: ProductMedia[],
  stored: ProductMedia[],
): ProductMedia[] {
  const blank = (s: string | undefined) => !s?.trim();
  const alts = (list: ProductMedia[], id: string): I18n =>
    list.find((m) => m.asset_id === id)?.alt_i18n ?? {};
  return draft.map((m) => {
    const before = alts(loaded, m.asset_id);
    const picked = Object.entries(alts(stored, m.asset_id)).filter(
      ([l, v]) => !blank(v) && blank(m.alt_i18n?.[l]) && blank(before[l]),
    );
    return picked.length ? { ...m, alt_i18n: { ...m.alt_i18n, ...Object.fromEntries(picked) } } : m;
  });
}

/** Moves the item at `from` by `delta` positions (clamped); returns a new array. */
export function move<T>(items: readonly T[], from: number, delta: number): T[] {
  const to = Math.max(0, Math.min(items.length - 1, from + delta));
  const copy = [...items];
  const [item] = copy.splice(from, 1);
  if (item !== undefined) copy.splice(to, 0, item);
  return copy;
}
