import { createQuery, type QueryClient } from "@tanstack/solid-query";
import { api, type Schemas, tenantHeader, unwrap } from "./api.ts";
import { flatten } from "./category-tree.ts";
import { tenantKey } from "./me.ts";

export type Proposal = Schemas["Proposal"];
export type EntityType = Schemas["EntityType"];
export type Change = Schemas["Change"];
export type BulkPlan = Schemas["BulkPlan"];
export type Operation = Schemas["Operation"];
export type Conversation = Schemas["AiChatConversation"];
export type ChatMessage = Schemas["AiChatMessage"];
export type AssistantMessage = Extract<ChatMessage, { role: "assistant" }>;
export type ChatContext = Schemas["AiChatNewContext"];

type SnakeCase<S extends string> = S extends `${infer Head}${infer Tail}`
  ? `${Head extends Lowercase<Head> ? Head : `_${Lowercase<Head>}`}${SnakeCase<Tail>}`
  : S;
export type ChatPage = SnakeCase<Uncapitalize<Schemas["AiAdminPage"]>>;

export function chatContext(page: ChatPage, id?: string): ChatContext {
  return { page: page as unknown as ChatContext["page"], id };
}

/** Polling interval while a job runs. */
const POLL_MS = 1000;

export const aiUsage = () =>
  unwrap(api.GET("/admin/v1/ai/usage", { params: { header: tenantHeader() } }));

/** The shop's AI usage and provider (`fake` = demo fixtures). */
export function useAiUsage() {
  return createQuery(() => ({ queryKey: tenantKey("ai-usage"), queryFn: aiUsage }));
}

export function whyWithoutAi(
  usage: Pick<Schemas["UsageSummary"], "provider" | "tokens_used" | "tokens_quota">,
): "off" | "usedUp" | undefined {
  if (usage.provider === "disabled") return "off";
  return usage.tokens_used >= usage.tokens_quota ? "usedUp" : undefined;
}

export function useConversations(enabled: () => boolean) {
  return createQuery(() => ({
    queryKey: tenantKey("ai-conversations"),
    enabled: enabled(),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/ai/conversations", { params: { header: tenantHeader() } })),
  }));
}

export function replyPending(c: Conversation | undefined): boolean {
  const last = c?.messages.at(-1);
  return last?.role === "assistant" && last.reply.status === "pending";
}

export function useConversation(id: () => string | null) {
  return createQuery(() => ({
    queryKey: tenantKey("ai-conversation", id()),
    enabled: id() !== null,
    reconcile: "id",
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/ai/conversations/{id}", {
          params: { header: tenantHeader(), path: { id: id() ?? "" } },
        }),
      ),
    refetchInterval: (q: { state: { data?: Conversation } }) =>
      replyPending(q.state.data) ? POLL_MS : false,
  }));
}

/** A proposal, polled until it is no longer `pending`. */
export function useProposal(id: () => string) {
  return createQuery(() => ({
    queryKey: tenantKey("ai-proposal", id()),
    reconcile: "id",
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/ai/proposals/{id}", {
          params: { header: tenantHeader(), path: { id: id() } },
        }),
      ),
    refetchInterval: (q: { state: { data?: Proposal } }) =>
      q.state.data?.status === "pending" ? POLL_MS : false,
  }));
}

export type ShopStart = Schemas["ShopStart"];

export function useShopStart() {
  return createQuery(() => ({
    queryKey: tenantKey("shop-start"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/ai/shop-start", { params: { header: tenantHeader() } })),
    refetchInterval: (q: { state: { data?: Schemas["CurrentShopStart"] } }) =>
      q.state.data?.proposal?.status === "pending" ? POLL_MS : false,
  }));
}

/** A bulk plan, polled while the model plans or the job applies it. */
export function useBulkPlan(id: () => string) {
  return createQuery(() => ({
    queryKey: tenantKey("ai-plan", id()),
    reconcile: "id",
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/ai/bulk-plans/{id}", {
          params: { header: tenantHeader(), path: { id: id() } },
        }),
      ),
    refetchInterval: (q: { state: { data?: BulkPlan } }) =>
      q.state.data?.status === "pending" || q.state.data?.status === "applying" ? POLL_MS : false,
  }));
}

interface EntityLink {
  href: string;
  names: Record<string, string>;
}

async function loadEntity(type: EntityType, id: string): Promise<EntityLink> {
  const params = { header: tenantHeader(), path: { id } };
  const names = <T extends { locale: string }>(list: readonly T[], name: (tr: T) => string) =>
    Object.fromEntries(list.map((tr) => [tr.locale, name(tr)]));
  switch (type) {
    case "product": {
      const p = await unwrap(api.GET("/admin/v1/products/{id}", { params }));
      return { href: `/products/${id}`, names: names(p.translations, (tr) => tr.name) };
    }
    case "category": {
      const tree = await unwrap(
        api.GET("/admin/v1/categories", { params: { header: tenantHeader() } }),
      );
      const node = flatten(tree.items).find((row) => row.node.id === id)?.node;
      return { href: "/categories", names: names(node?.translations ?? [], (tr) => tr.name) };
    }
    case "page": {
      const p = await unwrap(api.GET("/admin/v1/pages/{id}", { params }));
      const list = p.kind === "blog_post" ? "/content/blog" : "/content/pages";
      return { href: `${list}/${id}`, names: names(p.translations, (tr) => tr.title) };
    }
    case "menu":
      return { href: "/content/menus", names: {} };
  }
}

export function useEntityLink(entity: () => { type: EntityType; id: string } | undefined) {
  return createQuery(() => ({
    queryKey: tenantKey("ai-entity", entity()?.type, entity()?.id),
    enabled: entity() !== undefined,
    queryFn: () => {
      const e = entity();
      if (!e) throw new Error("no entity");
      return loadEntity(e.type, e.id);
    },
  }));
}

const STORED: Record<EntityType, readonly string[]> = {
  product: ["product", "products", "price-history", "inventory"],
  category: ["categories"],
  page: ["content-page", "content-pages"],
  menu: ["menus"],
};

export function dropCachedRecords(
  qc: QueryClient,
  type: EntityType,
  shownRecords: "refetch" | "leave to form",
): void {
  const drop = (key: string, refetchType: "active" | "none") => {
    const queryKey = tenantKey(key);
    qc.removeQueries({ queryKey, type: "inactive" });
    void qc.invalidateQueries({ queryKey, refetchType });
  };
  for (const key of STORED[type]) drop(key, shownRecords === "refetch" ? "active" : "none");
  for (const key of ["ai-marks", "ai-entity"]) drop(key, "active");
}

/** Fields of an entity whose current text was written by AI. */
export function useAiMarks(entityType: () => EntityType, entityId: () => string | undefined) {
  return createQuery(() => ({
    queryKey: tenantKey("ai-marks", entityType(), entityId()),
    enabled: !!entityId(),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/ai/marks", {
          params: {
            header: tenantHeader(),
            query: { entity_type: entityType(), entity_id: entityId() ?? "" },
          },
        }),
      ),
  }));
}

export function altField(assetId: string): string {
  return `alt_${assetId.replaceAll("-", "")}`;
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

const TEXT_KEYS = ["text", "html", "alt", "caption", "label", "title"] as const;

const paragraph = (text: string) => `<p>${escapeHtml(text)}</p>`;

/** The texts of a page's blocks as HTML (translation previews). */
function blocksHtml(blocks: unknown[]): string {
  const out: string[] = [];
  const add = (from: Record<string, unknown>, keys: readonly string[]) => {
    for (const k of keys) {
      const v = from[k];
      if (typeof v !== "string" || !v.trim()) continue;
      if (!k.endsWith("html")) out.push(paragraph(v));
      else out.push(v.trimStart().startsWith("<") ? v : `<p>${v}</p>`);
    }
  };
  for (const b of blocks) {
    if (!isRecord(b)) continue;
    add(b, TEXT_KEYS);
    for (const item of Array.isArray(b.items) ? b.items : []) {
      if (isRecord(item)) add(item, ["question", "answer_html"]);
    }
    const rows = Array.isArray(b.rows) ? b.rows : [];
    for (const row of [b.columns, ...rows]) {
      const cells = Array.isArray(row) ? row.filter(Boolean) : [];
      if (cells.length) out.push(paragraph(cells.join(" | ")));
    }
  }
  return out.join("");
}

/** A proposed value as displayable text (HTML stays HTML; lists become paragraphs). */
export function displayValue(field: string, value: unknown): string {
  if (value === null || value === undefined) return "";
  if (typeof value === "string") return value;
  if (Array.isArray(value)) {
    if (field === "labels") {
      return value
        .map((l) => (isRecord(l) && typeof l.label === "string" ? paragraph(l.label) : ""))
        .join("");
    }
    return blocksHtml(value);
  }
  return escapeHtml(JSON.stringify(value));
}

/** Whether a field's value renders as HTML in previews. */
export function isHtml(field: string): boolean {
  return field.endsWith("html") || field === "blocks" || field === "labels";
}

export function escapeHtml(s: string): string {
  return s
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

/** Minor units as "12.90". */
export function minorToMajor(minor: number): string {
  const sign = minor < 0 ? "-" : "";
  const abs = Math.abs(minor);
  return `${sign}${Math.floor(abs / 100)}.${String(abs % 100).padStart(2, "0")}`;
}

/** How many more requests fit this month, at the average size so far; two leading digits. */
export function requestsLeft(u: Schemas["UsageSummary"]): number | undefined {
  const calls = u.by_feature.reduce((n, f) => n + f.calls, 0);
  if (calls === 0 || u.tokens_used === 0) return undefined;
  const left = Math.floor(((u.tokens_quota - u.tokens_used) * calls) / u.tokens_used);
  const step = 10 ** Math.max(0, String(Math.max(left, 0)).length - 2);
  return Math.max(0, Math.floor(left / step) * step);
}
