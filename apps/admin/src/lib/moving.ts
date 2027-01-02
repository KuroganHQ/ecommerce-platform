import type { TextKey } from "../i18n/index.ts";
import type { Schemas } from "./api.ts";

export type Move = Schemas["Move"];
export type MoveFile = Schemas["MoveFile"];
export type PartReport = Schemas["PartReport"];
export type Platform = Schemas["Platform"];
type Part = Schemas["Part"];

export const movePath = (platform?: Platform): string =>
  platform ? `/move?from=${platform}` : "/move";

export interface FileEntry {
  kind: string;
  title: TextKey;
  text: TextKey;
  steps: TextKey[];
  accept: string;
  link: boolean;
  ask: string[];
  first?: boolean;
}

export interface KeyEntry {
  name: string;
  label: TextKey;
  secret: boolean;
  hint?: TextKey;
  optional?: boolean;
}

/** Rights of a key: what to paste when it is made, and what to say when one is missing. */
export interface Rights {
  label: TextKey;
  hint: TextKey;
  all: readonly string[];
  missing: TextKey;
  missingDo: TextKey;
  special: Record<string, { text: TextKey; steps: TextKey[] }>;
}

export interface PlatformEntry {
  id: Platform;
  name: string;
  ways: Schemas["Way"][];
  files: FileEntry[];
  keys: KeyEntry[];
  keySteps: TextKey[];
  /** Where to get the optional keys. */
  optionalStep?: TextKey;
  /** Questions about the files that only the merchant can answer. */
  answers?: { name: string; label: TextKey; hint: TextKey }[];
  rights?: Rights;
}

const shoptet = (
  kind:
    | "products"
    | "categories"
    | "customers"
    | "orders"
    | "unsubscribed"
    | "newsletter"
    | "coupons"
    | "redirects",
  more: Partial<FileEntry> = {},
): FileEntry => ({
  kind,
  title: `move.shoptet.${kind}.title`,
  text: `move.shoptet.${kind}.text`,
  steps: [`move.shoptet.${kind}.s1`, `move.shoptet.${kind}.s2`, `move.shoptet.${kind}.s3`],
  accept: ".csv",
  link: false,
  ask: [],
  ...more,
});

const shopify = (
  kind: "products" | "customers" | "orders" | "redirects",
  more: Partial<FileEntry> = {},
): FileEntry => ({
  kind,
  title: `move.shopify.${kind}.title`,
  text: `move.shopify.${kind}.text`,
  steps: [`move.shopify.${kind}.s1`, `move.shopify.${kind}.s2`, `move.shopify.${kind}.s3`],
  accept: ".csv",
  link: false,
  ask: [],
  ...more,
});

export const SHOPIFY_RIGHTS = [
  "read_all_orders",
  "read_content",
  "read_customers",
  "read_discounts",
  "read_inventory",
  "read_locales",
  "read_locations",
  "read_online_store_navigation",
  "read_orders",
  "read_products",
  "read_publications",
  "read_translations",
] as const;

export const PLATFORMS: readonly PlatformEntry[] = [
  {
    id: "shoptet",
    name: "Shoptet",
    ways: ["files"],
    keys: [],
    keySteps: [],
    files: [
      shoptet("products", {
        accept: ".csv,.xml",
        link: true,
        first: true,
        ask: ["price", "stock", "image"],
      }),
      shoptet("categories", { link: true }),
      shoptet("customers", { link: true }),
      shoptet("orders", {
        link: true,
        ask: ["email", "currency", "status", "itemName", "itemAmount", "itemUnitPrice"],
      }),
      shoptet("unsubscribed"),
      shoptet("newsletter"),
      shoptet("coupons"),
      shoptet("redirects"),
    ],
  },
  {
    id: "shopify",
    name: "Shopify",
    ways: ["connection", "files"],
    keys: [
      {
        name: "shop",
        label: "move.shopify.shop",
        hint: "move.shopify.shopHint",
        secret: false,
      },
      {
        name: "client_id",
        label: "move.shopify.clientId",
        hint: "move.shopify.clientIdHint",
        secret: false,
        optional: true,
      },
      { name: "secret", label: "move.shopify.secret", secret: true },
    ],
    keySteps: [
      "move.shopify.k1",
      "move.shopify.k2",
      "move.shopify.k3",
      "move.shopify.k4",
      "move.shopify.k5",
      "move.shopify.k6",
    ],
    rights: {
      label: "move.shopify.scopes",
      hint: "move.shopify.scopesHint",
      all: SHOPIFY_RIGHTS,
      missing: "move.shopify.missing",
      missingDo: "move.shopify.missingDo",
      special: {
        protected_customer_data: {
          text: "move.shopify.people",
          steps: ["move.shopify.peopleDo", "move.shopify.peopleFiles"],
        },
        read_all_orders: { text: "move.shopify.lastOrders", steps: ["move.shopify.lastOrdersDo"] },
      },
    },
    files: [
      shopify("products", { first: true, ask: ["price", "stock", "image"] }),
      shopify("customers"),
      shopify("orders", { ask: ["email", "currency"] }),
      shopify("redirects"),
    ],
    answers: [
      {
        name: "prices_without_vat",
        label: "move.shopify.withoutVat",
        hint: "move.shopify.withoutVatHint",
      },
    ],
  },
];

export const hasKeys = (p: PlatformEntry, m: Pick<Move, "access">): boolean =>
  p.keys.every((k) => k.optional || m.access.includes(k.name));

export const platformOf = (id: string | undefined): PlatformEntry | undefined =>
  PLATFORMS.find((p) => p.id === id);

export function fieldKey(kind: string, field: string): TextKey {
  if (field === "code" && kind === "products") return "move.field.product_code";
  if (field === "code" && kind === "coupons") return "move.field.coupon_code";
  if (field === "title" && kind === "products") return "move.field.name";
  return `move.field.${field}` as TextKey;
}

export type NoteGroup = "hand" | "stays" | "know";

export const NOTES = {
  no_price: "hand",
  price_zero: "hand",
  price_unreadable: "hand",
  variant_without_price: "hand",
  currency_without_market: "hand",
  vat_assumed: "hand",
  vat_rate_unknown: "hand",
  stock_unknown: "hand",
  stock_shared: "hand",
  old_address_unknown: "hand",
  reviews_wait: "hand",
  sku_of_several: "hand",
  sku_taken: "hand",
  price_kept: "hand",
  stock_kept: "hand",
  hidden_there: "hand",
  variant_not_added: "hand",
  order_open: "hand",
  over_plan_limit: "hand",
  coupon_rule_unknown: "hand",
  options_unclear: "hand",
  sale_later: "hand",
  gone_there: "hand",
  orders_hidden: "hand",
  coupon_condition: "hand",
  automatic_discount: "hand",
  erased_here: "stays",
  menu_kept: "stays",
  consent_unproven: "stays",
  customer_prices: "stays",
  category_hidden: "stays",
  customer_without_email: "stays",
  order_without_email: "stays",
  order_date_unreadable: "stays",
  order_total_unreadable: "stays",
  order_currency_unreadable: "stays",
  order_line_left_out: "stays",
  row_incomplete: "stays",
  refused_here: "stays",
  nothing_to_sell: "stays",
  too_many_variants: "stays",
  variant_hidden: "stays",
  deleted_here: "stays",
  review_without_product: "stays",
  review_incomplete: "stays",
  address_with_query: "stays",
  address_foreign: "stays",
  address_taken: "stays",
  address_reserved: "stays",
  redirect_target_unknown: "stays",
  redirect_circle: "stays",
  menu_target_missing: "stays",
  menu_too_deep: "stays",
  category_circle: "stays",
  surcharge_left_out: "stays",
  gift_card: "stays",
  test_order: "stays",
  menu_without_place: "stays",
  coupon_over: "stays",
  video_left_out: "stays",
  price_changes: "know",
  stock_changes: "know",
  sale_price: "know",
  vat_added: "know",
  vat_added_standard: "know",
  currency_assumed: "know",
  stock_fraction: "know",
  sku_made: "know",
  ean_invalid: "know",
  hidden_as_draft: "know",
  restricted_as_draft: "know",
  text_shortened: "know",
  no_picture: "know",
  category_parent_missing: "know",
  address_incomplete: "know",
  consent_refused: "know",
  category_rules_lost: "know",
  menu_in_one_language: "know",
} as const satisfies Record<string, NoteGroup>;

type NoteCode = keyof typeof NOTES;
const isNote = (code: string): code is NoteCode => Object.hasOwn(NOTES, code);

const MEND: Partial<Record<NoteCode, string>> = {
  no_price: "/products?status=draft",
  currency_without_market: "/markets",
  stock_unknown: "/inventory",
  stock_shared: "/inventory",
  stock_kept: "/inventory",
  reviews_wait: "/marketing/reviews",
  coupon_rule_unknown: "/coupons",
  coupon_condition: "/coupons",
  over_plan_limit: "/billing",
};

export interface NoteRow {
  part: Part;
  code: string;
  text: TextKey;
  count: number;
  examples: string[];
  href?: string;
}

export function noteRows(parts: readonly PartReport[], group: NoteGroup): NoteRow[] {
  return parts
    .flatMap((p) =>
      p.notes.map((n) => {
        const known = isNote(n.code) ? n.code : undefined;
        return {
          part: p.part,
          code: n.code,
          group: known ? NOTES[known] : ("stays" as NoteGroup),
          text: `move.note.${known ?? "other"}` as TextKey,
          count: n.count,
          examples: n.examples,
          href: known && MEND[known],
        };
      }),
    )
    .filter((n) => n.group === group)
    .sort((a, b) => b.count - a.count);
}

export type CountKey = "created" | "adopted" | "known" | "updated";

export function gain(p: PartReport): { total: number; counts: { key: CountKey; n: number }[] } {
  const all: { key: CountKey; n: number }[] = (
    ["created", "adopted", "updated", "known"] as const
  ).map((key) => ({ key, n: p[key] }));
  const counts = all.filter((c) => c.n > 0);
  return { total: counts.reduce((sum, c) => sum + c.n, 0), counts };
}

const ENDED: readonly Move["status"][] = ["done", "cancelled"];
const BUSY: readonly Move["status"][] = ["reading", "writing"];

export const isOpen = (m: Pick<Move, "status">): boolean => !ENDED.includes(m.status);
export const isBusy = (m: Pick<Move, "status">): boolean => BUSY.includes(m.status);
export const picturesLeft = (m: Pick<Move, "pictures">): number =>
  m.pictures.waiting + m.pictures.processing;

export function shownMove(items: readonly Move[]): Move | undefined {
  return items.find(isOpen) ?? items.find((m) => m.status === "done");
}

export function stepOf(m: Move | undefined, editing = false): 1 | 2 | 3 | 4 {
  if (!m) return 1;
  if (m.status === "collecting" || editing) return 2;
  if (m.status === "reading" || m.status === "ready") return 3;
  return m.status === "failed" && m.failed_step !== "writing" ? 2 : 4;
}

export function written(m: Move): { done: number; total: number } {
  const sum = (parts: readonly PartReport[]) => parts.reduce((n, p) => n + p.read, 0);
  return { done: sum(m.result.parts), total: sum(m.report.parts) };
}

const FORESEEN: readonly string[] = [
  "price_changes",
  "stock_changes",
  "price_kept",
  "stock_kept",
  "variant_not_added",
  "deleted_here",
] satisfies NoteCode[];

export function resultOf(m: Pick<Move, "report" | "result">): PartReport[] {
  return m.report.parts.map((read) => {
    const did = m.result.parts.find((p) => p.part === read.part);
    if (!did) return read;
    const foreseen = read.read - read.created - read.adopted - read.updated - read.known;
    const said = read.notes.filter((n) => !FORESEEN.includes(n.code));
    const added = did.notes.filter((n) => !said.some((x) => x.code === n.code));
    return {
      ...read,
      created: did.created,
      adopted: did.adopted,
      known: did.known,
      updated: did.updated,
      active: did.active,
      pictures: did.pictures,
      left_out: read.left_out - foreseen + did.left_out,
      notes: [...said, ...added],
    };
  });
}
