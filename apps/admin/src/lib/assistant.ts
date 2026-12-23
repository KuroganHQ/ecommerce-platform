import { createEffect, createRoot, createSignal, on, onCleanup, untrack } from "solid-js";
import type { Dictionary } from "../i18n/en.ts";
import { t } from "../i18n/index.ts";
import { type ChatContext, type ChatPage, chatContext, type EntityType } from "./ai.ts";
import { type Schemas, submission, tenantId } from "./api.ts";
import { locate, sections } from "./nav.ts";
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

export interface Subject {
  name: string;
  context: ChatContext;
}

export function openSubject(path: string): Subject | undefined {
  const record = openRecord();
  if (record) return { name: record.label, context: chatContext(record.page, record.id) };
  const page = locate(path).page;
  return page?.chatPage ? { name: t(page.label), context: chatContext(page.chatPage) } : undefined;
}

export function askedSubject({ page, record }: Schemas["AiChatContext"]): Subject {
  const known = sections.flatMap((s) => s.pages).find((p) => p.chatPage === String(page));
  const pageName = known ? t(known.label) : "";
  const recordName =
    record && known?.chatPage === "orders"
      ? t("assistant.order", { number: record.label })
      : record?.label;
  return { name: recordName ?? pageName, context: { page, id: record?.id } };
}

export interface Draft {
  text: string;
  about?: Subject;
}

interface Request extends Draft {
  send: boolean;
}

export type Chat = { view: "last" } | { view: "new" } | { view: "open"; id: string };

const [panelOpen, setPanelOpen] = createSignal(false);
const [chat, setChat] = createSignal<Chat>({ view: "last" });
const [draft, setDraft] = createSignal<Draft>({ text: "" });
const [request, setRequest] = createSignal<Request>();
const [designRequest, setDesignRequest] = createSignal<string>();
const [runningPlans, setRunningPlans] = createSignal<readonly string[]>([]);
const [endedPlans, setEndedPlans] = createSignal(0);
const [announcement, announce] = createSignal("");

export {
  announce,
  announcement,
  chat,
  designRequest,
  draft,
  endedPlans,
  panelOpen,
  request,
  runningPlans,
  setChat,
  setDesignRequest,
  setRequest,
};

export const sameChat = (a: Chat, b: Chat): boolean =>
  a === b || (a.view === "open" && b.view === "open" && a.id === b.id);

type Scope = [user: string | undefined, shop: string | null];
const plansKey = ([user, shop]: Scope) => `admin.running-plans/${user}/${shop}`;
const storedPlans = (scope: Scope): string[] =>
  globalThis.sessionStorage?.getItem(plansKey(scope))?.split(",").filter(Boolean) ?? [];

function followPlans(ids: readonly string[]): void {
  setRunningPlans(ids);
  globalThis.sessionStorage?.setItem(plansKey([claims()?.sub, tenantId()]), ids.join(","));
}

export const watchPlan = (id: string): void =>
  untrack(() => {
    if (!runningPlans().includes(id)) followPlans([...runningPlans(), id]);
  });

export const unwatchPlan = (id: string): void =>
  untrack(() => followPlans(runningPlans().filter((other) => other !== id)));

export function planEnded(id: string): void {
  setEndedPlans((n) => n + 1);
  unwatchPlan(id);
}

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

function handOver(next: Request): void {
  if (chat().view === "last") setChat({ view: "new" });
  setRequest(next);
  openAssistant();
}

export const ask = (text: string): void => handOver({ text, send: true });

export const prepareRequest = (text: string): void =>
  handOver({ text, about: openSubject(window.location.pathname), send: false });

const lines = (...texts: string[]) => texts.filter((text) => text.trim()).join("\n");

export function typeDraft(text: string): void {
  setDraft((d) => (text.trim() ? { ...d, text } : { text }));
}

const aboutAnother = (a: Draft, b: Draft) =>
  a.about !== undefined &&
  b.about !== undefined &&
  (a.about.context.page !== b.about.context.page || a.about.context.id !== b.about.context.id);

export function addToDraft({ text, about }: Draft): void {
  setDraft((d) =>
    aboutAnother(d, { text, about })
      ? { text, about }
      : { text: lines(d.text, text), about: d.about ?? about },
  );
}

export function restoreDraft(unsent: Draft): void {
  setDraft((d) =>
    aboutAnother(d, unsent)
      ? d
      : { text: lines(unsent.text, d.text), about: d.about ?? unsent.about },
  );
}

const firstShopChosen = (before: Scope, now: Scope) => before[0] === now[0] && before[1] === null;
const sameScope = (before: Scope, now: Scope) => before[0] === now[0] && before[1] === now[1];

createRoot(() =>
  createEffect(
    on([() => claims()?.sub, tenantId], (now, before) => {
      if (before && sameScope(before, now)) return;
      setRunningPlans(storedPlans(now));
      if (!before || firstShopChosen(before, now)) return;
      setPanelOpen(false);
      setChat({ view: "last" });
      typeDraft("");
      setRequest(undefined);
      setDesignRequest(undefined);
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
