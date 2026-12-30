import { readFileSync } from "node:fs";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { cs } from "../i18n/cs.ts";
import { en } from "../i18n/en.ts";
import { sk } from "../i18n/sk.ts";
import { chatContext } from "./ai.ts";
import { setTenantId } from "./api.ts";
import {
  addToDraft,
  askedSubject,
  type Chat,
  chat,
  designRequest,
  draft,
  replyBlocks,
  restoreDraft,
  runningPlans,
  sameChat,
  setDesignRequest,
  suggestionsFor,
  typeDraft,
  unwatchPlan,
  watchPlan,
} from "./assistant.ts";
import { locate, sections } from "./nav.ts";

vi.hoisted(() => {
  vi.stubGlobal("document", { documentElement: {} });
  vi.stubGlobal("localStorage", { getItem: () => null, setItem: () => undefined });
  const tab = new Map<string, string>();
  vi.stubGlobal("sessionStorage", {
    getItem: (key: string) => tab.get(key) ?? null,
    setItem: (key: string, value: string) => tab.set(key, value),
  });
});

const apiPages = new Map(
  [
    ...readFileSync(
      new URL("../../../../crates/commerce/src/ai/chat/pages.rs", import.meta.url),
      "utf8",
    ).matchAll(/^ {4}\w+ "([a-z_]+)" "(\/[^"]*)" /gm),
  ].map(([, key, path]) => [path, key]),
);

describe("the page the assistant is told about", () => {
  it("is the API's key for every page of the menu", () => {
    const pages = sections.flatMap((s) => s.pages);
    const unknown = pages.filter((p) => p.chatPage === null).map((p) => p.href);
    expect(unknown).toEqual(["/platform/jobs", "/platform/apps"]);
    expect(
      Object.fromEntries(pages.filter((p) => p.chatPage).map((p) => [p.href, p.chatPage])),
    ).toEqual(Object.fromEntries(apiPages));
  });

  it("covers detail pages and leaves out pages the API does not know", () => {
    expect(locate("/products/42").page?.chatPage).toBe("products");
    expect(locate("/content/blog/42").page?.chatPage).toBe("blog");
    expect(locate("/settings").page?.chatPage).toBeNull();
    expect(locate("/account/security").page?.chatPage).toBeNull();
  });
});

describe("a reply as paragraphs and lists", () => {
  it("makes every line a paragraph and joins neighbouring items into one list", () => {
    expect(
      replyBlocks("Two orders wait.\n\n- 100165\n- 100166\nShip them today.\n- one more"),
    ).toEqual([
      { kind: "paragraph", text: "Two orders wait." },
      { kind: "list", items: ["100165", "100166"] },
      { kind: "paragraph", text: "Ship them today." },
      { kind: "list", items: ["one more"] },
    ]);
  });

  it("keeps markup, minus signs and dashes inside a line as text", () => {
    expect(replyBlocks("<b>5</b> - 3 = 2\n-5 % in SK\r\n  - indented item  ")).toEqual([
      { kind: "paragraph", text: "<b>5</b> - 3 = 2" },
      { kind: "paragraph", text: "-5 % in SK" },
      { kind: "list", items: ["indented item"] },
    ]);
    expect(replyBlocks(" \n ")).toEqual([]);
  });
});

describe("suggested requests", () => {
  const texts = (page: Parameters<typeof suggestionsFor>[0], record: boolean) =>
    suggestionsFor(page, record).map((key) => en.assistant.suggest[key]);

  it("fit the open record", () => {
    expect(texts("products", true)).toEqual([
      "Write a better description for this product",
      "Write the SEO title and meta description for this product",
      "Translate this product into Slovak",
    ]);
    expect(texts("content_pages", true)).toEqual([
      "Write the SEO title and meta description for this page",
      "Translate this page into Slovak",
    ]);
    expect(texts("menus", true)).toEqual(["Translate this menu into Slovak"]);
  });

  it("offer changes of many products on lists of products and prices", () => {
    expect(texts("products", false)[0]).toBe("Raise all prices by 5 %");
    expect(texts("price_lists", false)[0]).toBe("Raise all prices by 5 %");
  });

  it("are the general questions on every other page, or outside the menu", () => {
    const general = [
      "Which orders should I ship first?",
      "How were sales in the last 30 days?",
      "What should I fix in the shop first?",
    ];
    expect(texts("webhooks", false)).toEqual(general);
    expect(texts(undefined, false)).toEqual(general);
  });

  it("exist in every language", () => {
    for (const d of [cs, sk])
      expect(Object.keys(d.assistant.suggest)).toEqual(Object.keys(en.assistant.suggest));
  });
});

describe("the message being written", () => {
  const shirt = { name: "Shirt", context: chatContext("products", "1") };
  const hoodie = { name: "Hoodie", context: chatContext("products", "2") };
  beforeEach(() => typeDraft(""));

  it("keeps the record of a request until it is emptied", () => {
    addToDraft({ text: "Write the description.", about: shirt });
    typeDraft("Write the description. Be brief.");
    expect(draft()).toEqual({ text: "Write the description. Be brief.", about: shirt });
    typeDraft("");
    typeDraft("Something else");
    expect(draft()).toEqual({ text: "Something else" });
  });

  it("gets a further request about the same record on its own line", () => {
    typeDraft("Be brief.");
    addToDraft({ text: "Write the description.", about: shirt });
    addToDraft({ text: "Write the SEO title.", about: { ...shirt } });
    addToDraft({ text: "And hurry." });
    expect(draft()).toEqual({
      text: "Be brief.\nWrite the description.\nWrite the SEO title.\nAnd hurry.",
      about: shirt,
    });
  });

  it("starts anew with a request about another record", () => {
    addToDraft({ text: "Write the description.", about: shirt });
    addToDraft({ text: "Write the SEO title.", about: hoodie });
    expect(draft()).toEqual({ text: "Write the SEO title.", about: hoodie });
  });

  it("gets an unsent message back in front, with its record", () => {
    typeDraft("One more thing");
    restoreDraft({ text: "Write the description.", about: shirt });
    expect(draft()).toEqual({ text: "Write the description.\nOne more thing", about: shirt });
  });

  it("stays as it is when an unsent message about another record comes back", () => {
    addToDraft({ text: "Write the SEO title.", about: hoodie });
    restoreDraft({ text: "Write the description.", about: shirt });
    expect(draft()).toEqual({ text: "Write the SEO title.", about: hoodie });
  });
});

describe("a request that is sent again", () => {
  it("is about the record or page it was first asked about", () => {
    const asked = (page: Parameters<typeof chatContext>[0], id?: string, label = "") => ({
      page: chatContext(page).page,
      record: id ? { id, label } : null,
    });
    expect(askedSubject(asked("products", "1", "Shirt"))).toEqual({
      name: "Shirt",
      context: { page: "products", id: "1" },
    });
    expect(askedSubject(asked("price_lists")).context).toEqual({ page: "price_lists" });
    expect(askedSubject(asked("price_lists")).name).not.toBe("");
    expect(askedSubject(asked("orders", "7", "100165")).name).toContain("100165");
  });
});

describe("the chat a message was sent from", () => {
  it("is the same new chat or the same conversation, never another new chat", () => {
    const fresh: Chat = { view: "new" };
    expect(sameChat(fresh, fresh)).toBe(true);
    expect(sameChat(fresh, { view: "new" })).toBe(false);
    expect(sameChat({ view: "open", id: "a" }, { view: "open", id: "a" })).toBe(true);
    expect(sameChat({ view: "open", id: "a" }, { view: "open", id: "b" })).toBe(false);
  });
});

describe("switching the shop", () => {
  it("drops the draft, the design request, the watched plans and the chat", () => {
    setTenantId("shop-a");
    addToDraft({ text: "Secret", about: askedSubject({ page: "Products", record: null }) });
    setDesignRequest("Secret colours");
    watchPlan("plan-1");
    const before = chat();
    setTenantId("shop-b");
    expect(draft()).toEqual({ text: "" });
    expect(designRequest()).toBeUndefined();
    expect(runningPlans()).toEqual([]);
    expect(sameChat(before, chat())).toBe(false);
  });
});

describe("bulk changes that are followed", () => {
  it("are found again in the shop they belong to, until they end", () => {
    setTenantId("shop-c");
    watchPlan("plan-1");
    watchPlan("plan-2");
    unwatchPlan("plan-1");
    setTenantId("shop-d");
    expect(runningPlans()).toEqual([]);
    setTenantId("shop-c");
    expect(runningPlans()).toEqual(["plan-2"]);
  });

  it("are found again after the page is loaded again", async () => {
    setTenantId("shop-e");
    watchPlan("plan-3");
    vi.resetModules();
    const { setTenantId: chooseShop } = await import("./api.ts");
    const reloaded = await import("./assistant.ts");
    expect(reloaded.runningPlans()).toEqual([]);
    chooseShop("shop-e");
    expect(reloaded.runningPlans()).toEqual(["plan-3"]);
  });
});
