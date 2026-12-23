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

export interface VariantDraft {
  id?: string;
  sku: string;
  ean: string;
  weight_g: string;
  option_values: Record<string, string>;
  is_default: boolean;
}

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
  options: ProductOption[];
  variants: VariantDraft[];
  category_ids: string[];
  parameters: ParameterValue[];
  media: ProductMedia[];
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
  return {
    status: p.status,
    brand: p.brand ?? "",
    translations,
    options: p.options,
    variants: p.variants.map((v) => ({
      id: v.id,
      sku: v.sku,
      ean: v.ean ?? "",
      weight_g: v.weight_g == null ? "" : String(v.weight_g),
      option_values: v.option_values ?? {},
      is_default: v.is_default,
    })),
    category_ids: p.category_ids,
    parameters: p.parameters,
    media: p.media.map((m) => ({ ...m, alt_i18n: { ...m.alt_i18n } })),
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

function compactOptions(options: readonly ProductOption[]): ProductOption[] {
  return options.map((o) => ({
    ...o,
    name_i18n: compactI18n(o.name_i18n),
    values: o.values.map(({ swatch, ...v }) => ({
      ...v,
      name_i18n: compactI18n(v.name_i18n),
      ...(swatch?.trim() ? { swatch: swatch.trim() } : {}),
    })),
  }));
}

export function settleOptions(
  options: readonly ProductOption[],
  codeFor: (value: ProductOption["values"][number], taken: readonly string[]) => string,
  variants: readonly VariantDraft[] = [],
): ProductOption[] {
  return options.map((o) => {
    const taken: string[] = [];
    const used = new Set(variants.map((v) => v.option_values[o.code]));
    return {
      ...o,
      name_i18n: compactI18n(o.name_i18n),
      values: o.values.map((v) => {
        const code = used.has(v.code) ? v.code : codeFor(v, taken);
        taken.push(code);
        return { ...v, code, name_i18n: compactI18n(v.name_i18n) };
      }),
    };
  });
}

/** The API document for a draft; throws `DraftError` for values it cannot represent. */
export function draftToInput(d: ProductDraft): ProductInput {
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
    options: compactOptions(d.options),
    variants: d.variants.map((v) => ({
      ...(v.id ? { id: v.id } : {}),
      sku: v.sku.trim(),
      ean: opt(v.ean),
      weight_g: weight(v.weight_g),
      option_values: v.option_values,
      is_default: v.is_default,
    })),
    category_ids: d.category_ids,
    // Number inputs hold their text until saving.
    parameters: d.parameters.map((p) =>
      typeof p.value === "string" ? { ...p, value: num(p.value, "invalid_parameter_value") } : p,
    ),
    media: d.media.map((m) => ({ ...m, alt_i18n: compactI18n(m.alt_i18n ?? {}) })),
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
  media: ProductMedia[];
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
    variants: variantMatrix([], [], skuBase(slug) + suffix),
  });
}

/** Option/value code from a label: `[a-z0-9][a-z0-9_-]*`, at most 64 characters. */
export function codify(text: string): string {
  return slugify(text).slice(0, 64).replace(/-+$/, "");
}

/** The API's limit per product. */
export const MAX_VARIANTS = 500;

/**
 * Every combination of option values as a variant, in option order. An existing variant stays
 * the combination it is; when options were added or removed it becomes the first free one that
 * agrees with the values it still has, the default variant first. A product's only variant
 * becomes the combination at `heir`. New combinations get a SKU derived from `skuBase`.
 */
export function variantMatrix(
  options: readonly ProductOption[],
  existing: readonly VariantDraft[],
  skuBase: string,
  heir = 0,
): VariantDraft[] {
  // Count before materialising: a few options with many values explode combinatorially.
  const count = options.reduce((n, o) => n * o.values.length, 1);
  if (count > MAX_VARIANTS) throw new DraftError("too_many_variants");
  const codes = options.map((o) => o.code);
  let combos: Record<string, string>[] = [{}];
  for (const o of options) {
    combos = combos.flatMap((c) => o.values.map((v) => ({ ...c, [o.code]: v.code })));
  }
  const kept = new Map<Record<string, string>, VariantDraft>();
  const same = (combo: Record<string, string>, v: VariantDraft) =>
    Object.keys(v.option_values).length === codes.length &&
    codes.every((c) => v.option_values[c] === combo[c]);
  const moved = existing.filter((v) => {
    const combo = combos.find((c) => same(c, v));
    if (!combo || kept.has(combo)) return true;
    kept.set(combo, v);
    return false;
  });
  for (const v of moved.sort((a, b) => Number(b.is_default) - Number(a.is_default))) {
    const free = combos.filter(
      (combo) =>
        !kept.has(combo) &&
        codes.every((c) => !(c in v.option_values) || v.option_values[c] === combo[c]),
    );
    const combo = (existing.length === 1 ? free[heir] : undefined) ?? free[0];
    if (combo) kept.set(combo, v);
  }
  const base = skuBase.trim().toUpperCase().replace(/\s+/g, "-") || "SKU";
  const out = combos.map((values) => {
    const variant = kept.get(values);
    if (variant) return { ...variant, option_values: values };
    const suffix = codes.map((c) => values[c]?.toUpperCase()).join("-");
    return {
      sku: suffix ? `${base}-${suffix}` : base,
      ean: "",
      weight_g: "",
      option_values: values,
      is_default: false,
    };
  });
  if (out.length > 0 && !out.some((v) => v.is_default)) {
    out[0] = { ...(out[0] as VariantDraft), is_default: true };
  }
  return out;
}

export function variantsMatchOptions(
  options: readonly ProductOption[],
  variants: readonly VariantDraft[],
): boolean {
  const complete = variants.every(
    (v) =>
      Object.keys(v.option_values).length === options.length &&
      options.every((o) => o.values.some((x) => x.code === v.option_values[o.code])),
  );
  return (
    complete &&
    options.every((o) =>
      o.values.every((x) => variants.some((v) => v.option_values[o.code] === x.code)),
    )
  );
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
      [
        ...stored.parameters.filter((p) => !p.variant_sku),
        ...mine.parameters.filter((p) => p.variant_sku),
      ],
      (p) => `${p.parameter_id}/${p.variant_sku ?? ""}`,
    ),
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
