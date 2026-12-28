import { Dialog as KDialog } from "@kobalte/core/dialog";
import { Alert, Badge, Button, ErrorState, Icon, TextField } from "@platform/ui";
import { useLocation } from "@solidjs/router";
import { createMutation, useQueryClient } from "@tanstack/solid-query";
import {
  createEffect,
  createSignal,
  For,
  type JSX,
  Match,
  on,
  onCleanup,
  onMount,
  Show,
  Switch,
  untrack,
} from "solid-js";
import { errorMessage, formatDateTime, t } from "../../i18n/index.ts";
import { replyPending, useAiUsage, useConversation, useConversations } from "../../lib/ai.ts";
import { ApiError, api, unwrap } from "../../lib/api.ts";
import {
  addToDraft,
  announce,
  announcement,
  askedSubject,
  type Chat,
  chat,
  closeAssistant,
  type Draft,
  draft,
  messageSubmission,
  openAssistant,
  openRecord,
  openSubject,
  panelOpen,
  request,
  restoreDraft,
  type Subject,
  type Suggestion,
  sameChat,
  setChat,
  setRequest,
  suggestionsFor,
  TOGGLE_ID,
  typeDraft,
} from "../../lib/assistant.ts";
import { tenantKey } from "../../lib/me.ts";
import { locate } from "../../lib/nav.ts";
import { QueryState } from "../Page.tsx";
import { Reply, Sent, Working } from "./messages.tsx";

const titleClass = "truncate text-base font-semibold text-heading";
const WIDE = "(min-width: 80rem)";

export function AssistantToggle() {
  return (
    <Button
      id={TOGGLE_ID}
      icon="flow-ai"
      class="@max-4xl:w-control @max-4xl:px-0"
      aria-expanded={panelOpen()}
      onClick={() => (panelOpen() ? closeAssistant() : openAssistant())}
    >
      <span class="@max-4xl:sr-only">{t("assistant.title")}</span>
    </Button>
  );
}

export function AssistantPanel() {
  const query = window.matchMedia(WIDE);
  const [docked, setDocked] = createSignal(query.matches);
  const resized = () => setDocked(query.matches);
  query.addEventListener("change", resized);
  onCleanup(() => query.removeEventListener("change", resized));

  return (
    <Show when={panelOpen()}>
      <Show when={docked()} fallback={<Overlay />}>
        <section
          ref={(el) =>
            el.addEventListener("keydown", (e) => {
              if (e.key === "Escape" && !e.defaultPrevented) closeAssistant();
            })
          }
          aria-labelledby="assistant-h"
          class="sticky top-0 h-dvh w-95 shrink-0 py-4 pr-4"
        >
          <div class="flex h-full flex-col overflow-hidden rounded-lg border border-border bg-background">
            <Panel
              title={
                <h2 id="assistant-h" class={titleClass}>
                  {t("assistant.title")}
                </h2>
              }
            />
          </div>
        </section>
      </Show>
    </Show>
  );
}

function Overlay() {
  const leave = () => closeAssistant();
  window.addEventListener("popstate", leave);
  onCleanup(() => window.removeEventListener("popstate", leave));
  return (
    <KDialog open onOpenChange={(open) => !open && closeAssistant()}>
      <KDialog.Portal>
        <KDialog.Overlay class="fixed inset-0 z-40 bg-overlay" />
        <KDialog.Content
          class="fixed inset-y-0 right-0 z-50 flex w-full flex-col bg-background outline-none md:w-95 md:shadow-overlay"
          onClick={(e: MouseEvent) => {
            if (e.target instanceof Element && e.target.closest("a"))
              closeAssistant(document.getElementById("main"));
          }}
        >
          <Panel title={<KDialog.Title class={titleClass}>{t("assistant.title")}</KDialog.Title>} />
        </KDialog.Content>
      </KDialog.Portal>
    </KDialog>
  );
}

interface Outgoing extends Draft {
  chat: Chat;
}

const conversationId = (c: Chat) => (c.view === "open" ? c.id : null);

function Panel(props: { title: JSX.Element }) {
  const qc = useQueryClient();
  const location = useLocation();
  const usage = useAiUsage();
  const off = () => usage.data?.provider === "disabled";
  const [listing, setListing] = createSignal(false);
  const recent = useConversations(() => listing() || chat().view === "last");
  const id = () => conversationId(chat());
  const conversation = useConversation(id);
  const messages = () => (id() ? (conversation.data?.messages ?? []) : []);

  createEffect(() => {
    if (chat().view !== "last" || !(recent.data || recent.isError)) return;
    const last = recent.data?.items[0];
    setChat(last ? { view: "open", id: last.id } : { view: "new" });
  });

  const sees = () => openSubject(location.pathname);
  const about = () => draft().about ?? sees();

  const send = createMutation(() => ({
    mutationFn: async (m: Outgoing) => {
      const shop = tenantKey();
      const conversation = conversationId(m.chat);
      const body = { message: m.text, context: m.about?.context };
      const header = messageSubmission.header([conversation, body]);
      const c = await unwrap(
        conversation
          ? api.POST("/admin/v1/ai/conversations/{id}/messages", {
              params: { header, path: { id: conversation } },
              body,
            })
          : api.POST("/admin/v1/ai/conversations", { params: { header }, body }),
      );
      return { c, shop };
    },
    onSuccess: ({ c, shop }, m) => {
      messageSubmission.done();
      qc.setQueryData([...shop, "ai-conversation", c.id], c);
      void qc.invalidateQueries({ queryKey: [...shop, "ai-conversations"] });
      if (sameChat(chat(), m.chat)) setChat({ view: "open", id: c.id });
    },
    onError: (e, m) => {
      if (!sameChat(chat(), m.chat)) return;
      announce("");
      const gone = e instanceof ApiError && e.code === "invalid_context";
      restoreDraft({ text: m.text, about: gone ? undefined : m.about });
      if (e instanceof ApiError && e.code === "reply_pending") void conversation.refetch();
    },
  }));
  const sendError = () => {
    const e = send.error;
    if (e instanceof ApiError && e.code === "reply_pending") return t("assistant.replyPending");
    if (e instanceof ApiError && e.code === "invalid_context") return t("assistant.recordGone");
    return errorMessage(e);
  };
  const waiting = () => send.isPending || replyPending(id() ? conversation.data : undefined);

  let input: HTMLFormElement | undefined;
  const focusInput = () =>
    setTimeout(() => {
      const box = input?.querySelector("textarea");
      box?.focus();
      box?.setSelectionRange(box.value.length, box.value.length);
    });
  const submit = (text: string, about: Subject | undefined) => {
    announce(t("assistant.working"));
    send.mutate({ text, about, chat: chat() });
  };
  const submitDraft = () => {
    const text = draft().text.trim();
    if (!text || waiting()) return;
    const subject = about();
    typeDraft("");
    submit(text, subject);
  };

  onMount(() => {
    announce("");
    focusInput();
  });
  createEffect(() => {
    const next = request();
    if (!next) return;
    untrack(() => {
      setRequest(undefined);
      setListing(false);
      if (off()) return;
      if (next.send && !waiting()) submit(next.text, sees());
      else addToDraft(next);
      focusInput();
    });
  });

  let awaited: string | undefined;
  createEffect(() => {
    const last = messages().at(-1);
    if (last?.role !== "assistant") return;
    const { reply } = last;
    if (reply.status === "pending") {
      awaited = last.id;
      return;
    }
    if (awaited !== last.id) return;
    awaited = undefined;
    announce(reply.status === "done" ? reply.text : t(`assistant.failed_${reply.error}`));
    void qc.invalidateQueries({ queryKey: tenantKey("ai-usage") });
  });

  const open = (next: { view: "new" } | { view: "open"; id: string }) => {
    send.reset();
    setListing(false);
    setChat(next);
    focusInput();
  };

  return (
    <>
      <header class="flex shrink-0 items-center gap-1 border-b border-border py-2 pr-2 pl-4">
        <div class="flex min-w-0 flex-1 items-center gap-2">
          {props.title}
          <Show when={usage.data?.provider === "fake"}>
            <Badge tone="info">{t("ai.demo")}</Badge>
          </Show>
        </div>
        <Button
          category="tertiary"
          iconOnly
          icon="history"
          aria-label={t("assistant.recent")}
          aria-expanded={listing()}
          onClick={() => setListing(!listing())}
        />
        <Button
          category="tertiary"
          iconOnly
          icon="new-chat"
          aria-label={t("assistant.newChat")}
          onClick={() => open({ view: "new" })}
        />
        <Button
          category="tertiary"
          iconOnly
          icon="close"
          aria-label={t("assistant.close")}
          onClick={() => closeAssistant()}
        />
      </header>
      <p role="status" class="sr-only">
        {announcement()}
      </p>
      <Show
        when={!listing()}
        fallback={
          <Recent
            query={recent}
            current={id()}
            onPick={(picked) => open({ view: "open", id: picked })}
          />
        }
      >
        <Log follow={`${id()} ${messages().length} ${send.isPending}`}>
          <Switch>
            <Match when={chat().view === "last" || (id() && conversation.isPending)}>
              <Working text={t("common.loading")} />
            </Match>
            <Match when={id() && conversation.isError}>
              <ErrorState
                title={t("common.errorLoad")}
                description={errorMessage(conversation.error)}
                action={
                  <Button onClick={() => void conversation.refetch()}>{t("common.retry")}</Button>
                }
              />
            </Match>
            <Match when={messages().length === 0 && !send.isPending}>
              <Show when={!off()}>
                <Hello
                  demo={usage.data?.provider === "fake"}
                  suggestions={suggestionsFor(
                    openRecord()?.page ?? locate(location.pathname).page?.chatPage ?? undefined,
                    openRecord() !== undefined,
                  )}
                  onPick={(text) => {
                    submit(text, sees());
                    focusInput();
                  }}
                />
              </Show>
            </Match>
          </Switch>
          <ol class="flex flex-col gap-4 empty:hidden">
            <For each={messages()}>
              {(m, i) => {
                const asked = () => {
                  const before = messages()[i() - 1];
                  return before?.role === "user" ? before : undefined;
                };
                const again = () => {
                  const a = asked();
                  if (!a) return;
                  const subject = a.context ? askedSubject(a.context) : undefined;
                  if (waiting()) addToDraft({ text: a.text, about: subject });
                  else submit(a.text, subject);
                };
                return (
                  <li class="contents">
                    {m.role === "user" ? (
                      <Sent text={m.text} />
                    ) : (
                      <Reply
                        message={m}
                        asked={asked()?.text}
                        last={i() === messages().length - 1}
                        onAgain={again}
                      />
                    )}
                  </li>
                );
              }}
            </For>
            <Show when={send.isPending && send.variables}>
              {(m) => (
                <li class="contents">
                  <Sent text={m().text} />
                  <Working text={t("assistant.working")} />
                </li>
              )}
            </Show>
          </ol>
        </Log>
        <Show
          when={!off()}
          fallback={
            <div class="shrink-0 border-t border-border p-3">
              <Alert tone="neutral" title={t("assistant.off")}>
                {t("assistant.offHint")}
              </Alert>
            </div>
          }
        >
          <form
            ref={input}
            class="flex shrink-0 flex-col gap-2 border-t border-border p-3"
            onSubmit={(e) => {
              e.preventDefault();
              submitDraft();
            }}
            onKeyDown={(e) => {
              if (e.key !== "Enter" || e.shiftKey || e.isComposing) return;
              if (!(e.target instanceof HTMLTextAreaElement)) return;
              e.preventDefault();
              submitDraft();
            }}
          >
            <Show when={send.isError}>
              <Alert tone="error">{sendError()}</Alert>
            </Show>
            <Show when={about()}>
              {(s) => (
                <p class="flex max-w-full items-center gap-1.5 self-start rounded-sm border border-border px-2 py-0.5 text-xs text-muted-foreground">
                  <Icon name="flow-ai" size={12} />
                  <span class="truncate">{t("assistant.sees", { name: s().name })}</span>
                </p>
              )}
            </Show>
            <div class="flex items-end gap-2">
              <TextField
                class="min-w-0 flex-1"
                label={t("assistant.message")}
                hideLabel
                multiline
                rows={2}
                inputClass="min-h-14"
                maxLength={4000}
                placeholder={t("assistant.placeholder")}
                value={draft().text}
                onChange={typeDraft}
              />
              <Button type="submit" variant="confirm" disabled={waiting() || !draft().text.trim()}>
                {t("assistant.send")}
              </Button>
            </div>
            <p class="text-xs text-muted-foreground">{t("assistant.approval")}</p>
          </form>
        </Show>
      </Show>
    </>
  );
}

function Log(props: { follow: string; children: JSX.Element }) {
  let box: HTMLElement | undefined;
  let content: HTMLDivElement | undefined;
  let following = true;
  let placed = 0;
  const place = () => {
    if (!following || !box || !content) return;
    const sent = [...content.querySelectorAll<HTMLElement>("[data-sent]")].at(-1);
    box.scrollTop = (sent?.offsetTop ?? 0) - 16;
    placed = box.scrollTop;
  };
  createEffect(
    on(
      () => props.follow,
      () => {
        following = true;
        place();
      },
    ),
  );
  onMount(() => {
    const observer = new ResizeObserver(place);
    if (content) observer.observe(content);
    onCleanup(() => observer.disconnect());
  });
  return (
    <section
      ref={box}
      aria-label={t("assistant.messages")}
      // biome-ignore lint/a11y/noNoninteractiveTabindex: the scrollable region must be reachable by keyboard
      tabIndex={0}
      class="relative min-h-0 flex-1 overflow-y-auto p-4"
      onScroll={(e) => {
        if (Math.abs(e.currentTarget.scrollTop - placed) > 2) following = false;
      }}
    >
      <div ref={content} class="flex flex-col gap-4">
        {props.children}
      </div>
    </section>
  );
}

function Hello(props: {
  demo: boolean;
  suggestions: readonly Suggestion[];
  onPick: (text: string) => void;
}) {
  return (
    <div class="flex flex-col gap-4 text-sm">
      <div class="flex flex-col gap-1">
        <p class="font-semibold text-heading">{t("assistant.hello")}</p>
        <p class="text-muted-foreground">{t("assistant.helloHint")}</p>
        <Show when={props.demo}>
          <p class="text-muted-foreground">{t("ai.demoHint")}</p>
        </Show>
      </div>
      <ul class="flex flex-col gap-2">
        <For each={props.suggestions}>
          {(key) => (
            <li>
              <button
                type="button"
                class="w-full rounded-md border border-border px-3 py-2 text-left hover:bg-subtle"
                onClick={() => props.onPick(t(`assistant.suggest.${key}`))}
              >
                {t(`assistant.suggest.${key}`)}
              </button>
            </li>
          )}
        </For>
      </ul>
    </div>
  );
}

function Recent(props: {
  query: ReturnType<typeof useConversations>;
  current: string | null;
  onPick: (id: string) => void;
}) {
  return (
    <section
      aria-label={t("assistant.recent")}
      class="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-4"
    >
      <h3 class="text-sm font-semibold text-heading">{t("assistant.recent")}</h3>
      <QueryState query={props.query}>
        {(list) => (
          <Show
            when={list.items.length > 0}
            fallback={<p class="text-sm text-muted-foreground">{t("assistant.noRecent")}</p>}
          >
            <ul class="flex flex-col gap-1">
              <For each={list.items}>
                {(c) => (
                  <li>
                    <button
                      type="button"
                      aria-current={c.id === props.current ? "true" : undefined}
                      class="flex w-full flex-col gap-0.5 rounded-md px-3 py-2 text-left text-sm hover:bg-muted aria-[current=true]:bg-selected"
                      onClick={() => props.onPick(c.id)}
                    >
                      <span class="w-full truncate font-semibold text-heading">{c.title}</span>
                      <span class="figures text-xs text-muted-foreground">
                        {formatDateTime(c.updated_at)}
                      </span>
                    </button>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        )}
      </QueryState>
    </section>
  );
}
