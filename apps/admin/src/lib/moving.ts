/**
 * Moving a whole shop here (`/move`). A platform is one entry of `PLATFORMS`: its ways, and for
 * each file or key the texts that lead through the old admin. A new platform adds an entry and
 * its texts, not a page.
 */
import type { TextKey } from "../i18n/index.ts";
import type { Schemas } from "./api.ts";

export type Move = Schemas["Move"];
export type MoveFile = Schemas["MoveFile"];
export type PartReport = Schemas["PartReport"];
export type Platform = Schemas["Platform"];
type Part = Schemas["Part"];

/** Where other pages send a merchant who has a shop elsewhere: `movePath("shoptet")`. */
export const movePath = (platform?: Platform): string =>
  platform ? `/move?from=${platform}` : "/move";

export interface FileEntry {
  /** As the API calls it. */
  kind: string;
  title: TextKey;
  text: TextKey;
  steps: TextKey[];
  accept: string;
  /** The old admin gives out a permanent link to it. */
  link: boolean;
  /** Worth asking for when the file has no such column, though the move works without it. */
  ask: string[];
  /** The move starts to make sense with this one. */
  first?: boolean;
}

export interface KeyEntry {
  name: string;
  label: TextKey;
  secret: boolean;
}

export interface PlatformEntry {
  id: Platform;
  name: string;
  ways: Schemas["Way"][];
  files: FileEntry[];
  keys: KeyEntry[];
  /** Steps that lead to the keys. */
  keySteps: TextKey[];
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
];

export const platformOf = (id: string | undefined): PlatformEntry | undefined =>
  PLATFORMS.find((p) => p.id === id);

/** The words of a field; `code` means something else in every file. */
export function fieldKey(kind: string, field: string): TextKey {
  if (field === "code" && kind === "products") return "move.field.product_code";
  if (field === "code" && kind === "coupons") return "move.field.coupon_code";
  return `move.field.${field}` as TextKey;
}

/** `hand`: the merchant has to do something; `stays`: does not come over; `know`: changed on the way. */
export type NoteGroup = "hand" | "stays" | "know";

export const NOTES = {
  no_price: "hand",
  price_zero: "hand",
  price_unreadable: "hand",
  variant_without_price: "hand",
  currency_without_market: "hand",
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
} as const satisfies Record<string, NoteGroup>;

type NoteCode = keyof typeof NOTES;
const isNote = (code: string): code is NoteCode => Object.hasOwn(NOTES, code);

/** Where the merchant mends it. */
const MEND: Partial<Record<NoteCode, string>> = {
  no_price: "/products?status=draft",
  currency_without_market: "/markets",
  stock_unknown: "/inventory",
  stock_shared: "/inventory",
  stock_kept: "/inventory",
  reviews_wait: "/marketing/reviews",
  coupon_rule_unknown: "/coupons",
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

/** The notes of a group over all parts, the most frequent first. */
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

/** What a part brings: the sum, and how it is made up when that says more than the sum. */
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

/** The open move, or else the last finished one. */
export function shownMove(items: readonly Move[]): Move | undefined {
  return items.find(isOpen) ?? items.find((m) => m.status === "done");
}

/** 1 to 4: which step of the page a move is on. */
export function stepOf(m: Move | undefined, editing = false): 1 | 2 | 3 | 4 {
  if (!m) return 1;
  if (m.status === "collecting" || editing) return 2;
  if (m.status === "reading" || m.status === "ready") return 3;
  return m.status === "failed" && m.failed_step !== "writing" ? 2 : 4;
}

/** Records written so far and in all. */
export function written(m: Move): { done: number; total: number } {
  const sum = (parts: readonly PartReport[]) => parts.reduce((n, p) => n + p.read, 0);
  return { done: sum(m.result.parts), total: sum(m.report.parts) };
}

/** What writing did, with what reading had already said about each part. */
export function resultOf(m: Pick<Move, "report" | "result">): PartReport[] {
  return m.report.parts.map((read) => {
    const did = m.result.parts.find((p) => p.part === read.part);
    if (!did) return read;
    // Lines the reader could not hand over at all never reached the writer.
    const foreseen = read.read - read.created - read.adopted - read.updated - read.known;
    const added = did.notes.filter((n) => !read.notes.some((x) => x.code === n.code));
    return {
      ...read,
      created: did.created,
      adopted: did.adopted,
      known: did.known,
      updated: did.updated,
      active: did.active,
      pictures: did.pictures,
      left_out: read.left_out - foreseen + did.left_out,
      notes: [...read.notes, ...added],
    };
  });
}
