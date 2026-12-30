import type { Schemas } from "./api.ts";

export { slugify } from "./product-form.ts";
export type Block = Schemas["Block"];
export type MenuEntry = Schemas["MenuEntry"];
export const BLOCK_TYPES = [
  "heading",
  "rich_text",
  "image",
  "button",
  "product_grid",
  "faq",
  "table",
] as const;
export function blankBlock(type: Block["type"]): Block {
  switch (type) {
    case "heading":
      return { type, text: "", level: 2 };
    case "rich_text":
      return { type, html: "" };
    case "image":
      return { type, asset_id: "", alt: "", caption: "" };
    case "button":
      return { type, label: "", href: "" };
    case "product_grid":
      return { type, title: "", product_ids: [] };
    case "faq":
      return { type, items: [] };
    case "table":
      return { type, caption: "", columns: ["", ""], rows: [["", ""]] };
  }
}

const isEmptyHtml = (html: string) =>
  html.replace(/<\/?(p|br|div|span)\b[^>]*>|&nbsp;/g, "").trim() === "";

const blank = (...texts: (string | undefined)[]) => texts.every((text) => !text?.trim());

export function isBlankBlock(block: Block): boolean {
  switch (block.type) {
    case "heading":
      return blank(block.text);
    case "rich_text":
      return false;
    case "image":
      return blank(block.asset_id, block.alt, block.caption);
    case "button":
      return blank(block.label, block.href);
    case "product_grid":
      return blank(block.title) && block.product_ids.length === 0;
    case "faq":
      return block.items.every((i) => blank(i.question) && isEmptyHtml(i.answer_html));
    case "table":
      return blank(block.caption, ...block.columns, ...block.rows.flat());
  }
}

export const blockSentAs = (blocks: readonly Block[], sent: number): number =>
  blocks.flatMap((b, i) => (isBlankBlock(b) ? [] : [i]))[sent] ?? -1;

export type Table = Extract<Block, { type: "table" }>;
export const MAX_COLUMNS = 12;
export const MAX_ROWS = 100;

type TableChange =
  | { row: number | "header"; column: number; text: string }
  | { addRow: true }
  | { addColumn: true }
  | { removeRow: number }
  | { removeColumn: number };

export function changeTable(table: Table, change: TableChange): Table {
  if ("addRow" in change) return { ...table, rows: [...table.rows, table.columns.map(() => "")] };
  if ("removeRow" in change) return { ...table, rows: removeItem(table.rows, change.removeRow) };
  const each = (edit: (cells: string[], row: number | "header") => string[]): Table => ({
    ...table,
    columns: edit(table.columns, "header"),
    rows: table.rows.map(edit),
  });
  if ("addColumn" in change) return each((cells) => [...cells, ""]);
  if ("removeColumn" in change) return each((cells) => removeItem(cells, change.removeColumn));
  return each((cells, row) =>
    row === change.row ? cells.map((c, i) => (i === change.column ? change.text : c)) : cells,
  );
}
export function moveItem<T>(items: readonly T[], index: number, delta: number): T[] {
  const next = [...items],
    target = index + delta;
  if (index < 0 || index >= items.length || target < 0 || target >= items.length) return next;
  const [item] = next.splice(index, 1);
  if (item !== undefined) next.splice(target, 0, item);
  return next;
}
export function removeItem<T>(items: readonly T[], index: number): T[] {
  return items.filter((_, i) => i !== index);
}
const MAX_WORDS = 20;
const MAX_WORD_LENGTH = 50;

export function addWords(group: readonly string[], typed: string): string[] {
  const words = [...group];
  for (const word of typed.split(/[,\p{Cc}]/u).map((w) => w.trim()))
    if (word && !words.some((w) => w.toLowerCase() === word.toLowerCase())) words.push(word);
  return words;
}

export function synonymProblem(
  group: readonly string[],
): "tooFew" | "tooMany" | "tooLong" | undefined {
  if (group.length < 2) return "tooFew";
  if (group.length > MAX_WORDS) return "tooMany";
  return group.some((w) => [...w].length > MAX_WORD_LENGTH) ? "tooLong" : undefined;
}

export type SearchState = "new" | "unsaved" | "saved";

export function searchState(
  search: string,
  groups: readonly (readonly string[])[],
  saved: readonly (readonly string[])[],
): SearchState {
  const used = (list: readonly (readonly string[])[]) =>
    list.some((g) => g.some((w) => w.toLowerCase() === search.toLowerCase()));
  if (!used(groups)) return "new";
  return used(saved) ? "saved" : "unsaved";
}

type Schedule = Pick<Schemas["PageInput"], "status" | "published_at">;
export type PageState = "draft" | "published" | "scheduled";

const isLater = (at: string | null | undefined, now: Date) =>
  !!at && Date.parse(at) > now.getTime();

export function pageState(page: Schedule, now = new Date()): PageState {
  if (page.status !== "published") return "draft";
  return isLater(page.published_at, now) ? "scheduled" : "published";
}

export function inState(page: Schedule, state: PageState, now = new Date()): Schedule {
  const later = isLater(page.published_at, now);
  if (state === "draft") return { status: "draft", published_at: page.published_at };
  if (state === "published")
    return { status: "published", published_at: later ? now.toISOString() : page.published_at };
  if (later) return { status: "published", published_at: page.published_at };
  const morning = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1, 9);
  return { status: "published", published_at: morning.toISOString() };
}

export type SaveEffect = "saveDraft" | "publishNow" | "publishLater" | "updateLive" | "takeDown";

export function saveEffect(saved: PageState | undefined, next: PageState): SaveEffect {
  if (next === "scheduled") return "publishLater";
  if (next === "published") return saved === "published" ? "updateLive" : "publishNow";
  return saved === "published" ? "takeDown" : "saveDraft";
}

export const publishable = <P extends Schedule>(
  page: P,
  saved: PageState | undefined,
  now = new Date(),
): P =>
  saved && !page.published_at && saveEffect(saved, pageState(page, now)) === "publishNow"
    ? { ...page, published_at: now.toISOString() }
    : page;

interface ShopAddress {
  shop_url?: string | null;
  items: readonly { is_default: boolean; default_locale: string }[];
}

export function pageShopUrl(
  page: Pick<Schemas["PageSummary"], "kind" | "status" | "published_at" | "slug">,
  markets: ShopAddress | undefined,
): string | undefined {
  if (pageState(page) !== "published" || !markets?.shop_url) return undefined;
  const shopLanguage = markets.items.find((m) => m.is_default)?.default_locale;
  const slug = shopLanguage && page.slug[shopLanguage];
  const folder = page.kind === "blog_post" ? "blog" : "pages";
  return slug ? `${markets.shop_url}/${folder}/${slug}` : undefined;
}

interface TreeNode {
  id: string;
  children: readonly { id: string }[];
}

export const menuFromCategories = (tree: readonly TreeNode[]): MenuEntry[] =>
  tree.map((c) => ({
    ...categoryEntry(c.id),
    children: c.children.map((child) => categoryEntry(child.id)),
  }));

const categoryEntry = (id: string): MenuEntry => ({
  link: { type: "category", id },
  label_i18n: {},
  children: [],
});

export function updateMenu(
  items: MenuEntry[],
  path: [number] | [number, number],
  change: (entry: MenuEntry) => MenuEntry,
): MenuEntry[] {
  return items.map((entry, i) =>
    i !== path[0]
      ? entry
      : path.length === 1
        ? change(entry)
        : {
            ...entry,
            children: (entry.children ?? []).map((child, j) =>
              j === path[1] ? change(child) : child,
            ),
          },
  );
}
export function legalPageOf<P extends Pick<Schemas["PageSummary"], "legal_type">>(
  missing: string,
  pages: P[],
): P | undefined {
  return pages.find((p) => p.legal_type === missing.split(":")[0]);
}
export function lacksLegalPage(
  missing: string[],
  pages: Pick<Schemas["PageSummary"], "legal_type">[],
): boolean {
  return missing.some((value) => !legalPageOf(value, pages));
}
/** `company_name`, `terms:cs`, `terms:cs (unfinished)` or a product name, as words. */
export function missingLabel(
  value: string,
  labels: Record<string, string>,
  language: (code: string) => string,
  unfinished: string,
): string {
  const [, type = "", locale = "", open] = /^(\w+):([\w-]+)( \(unfinished\))?$/.exec(value) ?? [];
  if (!labels[type]) return labels[value] ?? value;
  const page = `${labels[type]} (${language(locale)})`;
  return open ? `${page}: ${unfinished}` : page;
}
export function validContentHref(value: string): boolean {
  return (
    !/[\p{Cc}\s\\]/u.test(value) &&
    (/^\/(?!\/)/.test(value) || /^(https:\/\/[^/]+|mailto:[^@]+@.+|tel:[+\d][\d()-]*)/i.test(value))
  );
}

/** Explicit input shapes: API views contain fields rejected by deny_unknown_fields. */
export function pageInput(page: Schemas["PageInput"]): Schemas["PageInput"] {
  return {
    kind: page.kind,
    legal_type: page.legal_type ?? null,
    status: page.status ?? "draft",
    published_at: page.published_at ?? null,
    image_asset_id: page.image_asset_id ?? null,
    translations: page.translations.filter(
      (tr) =>
        tr.title.trim() ||
        tr.slug.trim() ||
        tr.excerpt?.trim() ||
        tr.seo_title?.trim() ||
        tr.seo_description?.trim() ||
        (tr.blocks?.length ?? 0) > 0,
    ),
    still_covers_experiments: page.still_covers_experiments ?? false,
  };
}
export function legalInput(entity: Schemas["LegalEntity"]): Schemas["LegalEntity"] {
  return {
    company_name: entity.company_name,
    company_id: entity.company_id,
    street: entity.street,
    city: entity.city,
    postal_code: entity.postal_code,
    country: entity.country.toUpperCase(),
    email: entity.email,
    phone: entity.phone,
    registry: entity.registry,
    returns_address: entity.returns_address,
  };
}
