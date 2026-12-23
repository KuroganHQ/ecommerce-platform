import { createEffect, createRoot, createSignal, on, onCleanup } from "solid-js";
import type { Dictionary } from "../i18n/en.ts";
import type { ChatPage, EntityType } from "./ai.ts";
import { submission, tenantId } from "./api.ts";
import { claims } from "./session.ts";

export type RecordPage = Extract<
  ChatPage,
  "products" | "categories" | "content_pages" | "blog" | "menus" | "orders"
>;

export interface OpenRecord {
  page: RecordPage;
  id: string;
  label: string;
  onSaved?: () => void;
}

const [openRecord, setOpenRecord] = createSignal<OpenRecord>();

export { openRecord };

export function useOpenRecord(record: () => OpenRecord | undefined): void {
  createEffect(() => {
    const mine = record();
    setOpenRecord(mine);
    onCleanup(() => setOpenRecord((now) => (now === mine ? undefined : now)));
  });
}

const ENTITY: Record<RecordPage, EntityType | null> = {
  products: "product",
  categories: "category",
  content_pages: "page",
  blog: "page",
  menus: "menu",
  orders: null,
};

export function openForm(entity: EntityType, id?: string): OpenRecord | undefined {
  const r = openRecord();
  return r?.onSaved && ENTITY[r.page] === entity && (id === undefined || r.id === id)
    ? r
    : undefined;
}

export type Chat = { view: "last" } | { view: "new" } | { view: "open"; id: string };

const [panelOpen, setPanelOpen] = createSignal(false);
const [chat, setChat] = createSignal<Chat>({ view: "last" });
const [draft, setDraft] = createSignal("");
const [request, setRequest] = createSignal<string>();
const [announcement, announce] = createSignal("");

export { announce, announcement, chat, draft, panelOpen, request, setChat, setDraft, setRequest };

export const messageSubmission = submission();

export const TOGGLE_ID = "assistant-toggle";
let opener: Element | null = null;

export function openAssistant(): void {
  opener = document.activeElement;
  setPanelOpen(true);
}

export function closeAssistant(focus: Element | null = opener): void {
  setPanelOpen(false);
  setTimeout(() => {
    const target =
      focus?.isConnected && focus !== document.body ? focus : document.getElementById(TOGGLE_ID);
    if (target instanceof HTMLElement) target.focus();
  });
}

export function ask(message: string): void {
  if (chat().view === "last") setChat({ view: "new" });
  setRequest(message);
  openAssistant();
}

export function addToDraft(message: string): void {
  setDraft((d) => (d.trim() ? `${message}\n${d}` : message));
}

type Scope = [user: string | undefined, shop: string | null];
const firstShopChosen = (before: Scope, now: Scope) => before[0] === now[0] && before[1] === null;
const sameScope = (before: Scope, now: Scope) => before[0] === now[0] && before[1] === now[1];

createRoot(() =>
  createEffect(
    on([() => claims()?.sub, tenantId], (now, before) => {
      if (!before || sameScope(before, now) || firstShopChosen(before, now)) return;
      setPanelOpen(false);
      setChat({ view: "last" });
      setDraft("");
      setRequest(undefined);
      announce("");
      setOpenRecord(undefined);
      opener = null;
    }),
  ),
);

export type ReplyBlock = { kind: "paragraph"; text: string } | { kind: "list"; items: string[] };

export function replyBlocks(text: string): ReplyBlock[] {
  const blocks: ReplyBlock[] = [];
  for (const line of text.split("\n").map((l) => l.trim())) {
    if (!line) continue;
    if (!line.startsWith("- ")) {
      blocks.push({ kind: "paragraph", text: line });
      continue;
    }
    const last = blocks.at(-1);
    const item = line.slice(2).trim();
    if (last?.kind === "list") last.items.push(item);
    else blocks.push({ kind: "list", items: [item] });
  }
  return blocks;
}

export type Suggestion = keyof Dictionary["assistant"]["suggest"];

const GENERAL: readonly Suggestion[] = ["shipFirst", "sales", "fixFirst"];

const FOR_RECORD: Record<RecordPage, readonly Suggestion[]> = {
  products: ["productDescription", "productSeo", "productTranslate"],
  categories: ["categoryDescription", "categorySeo", "categoryTranslate"],
  content_pages: ["pageSeo", "pageTranslate"],
  blog: ["articleSeo", "articleTranslate"],
  menus: ["menuTranslate"],
  orders: ["orderStatus", "shipFirst"],
};

const FOR_PAGE: Partial<Record<ChatPage, readonly Suggestion[]>> = {
  products: ["raisePrices", "bestSellers", "sales"],
  sales: ["raisePrices", "bestSellers"],
  price_lists: ["raisePrices", "bestSellers"],
  insights: ["fixFirst", "emptySearches", "sales"],
  search_synonyms: ["emptySearches"],
  theme: ["biggerGallery"],
};

const isRecordPage = (page: ChatPage): page is RecordPage => page in FOR_RECORD;

export function suggestionsFor(page: ChatPage | undefined, record: boolean): readonly Suggestion[] {
  if (!page) return GENERAL;
  if (record && isRecordPage(page)) return FOR_RECORD[page];
  return FOR_PAGE[page] ?? GENERAL;
}
