import { Alert, Button, buttonClass, Spinner } from "@platform/ui";
import { A } from "@solidjs/router";
import { For, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import type { AssistantMessage } from "../../lib/ai.ts";
import { replyBlocks, setDesignRequest } from "../../lib/assistant.ts";
import { locate } from "../../lib/nav.ts";
import { PlanCard } from "./PlanCard.tsx";
import { ProposalCard } from "./ProposalCard.tsx";
import { UsageLink } from "./parts.tsx";

export function Working(props: { text: string }) {
  return (
    <p class="flex items-center gap-2 text-sm text-muted-foreground">
      <Spinner size="sm" />
      {props.text}
    </p>
  );
}

export function Sent(props: { text: string }) {
  return (
    <p
      data-sent
      class="max-w-[85%] self-end rounded-lg border border-border bg-subtle px-3 py-2 text-sm break-words whitespace-pre-wrap text-heading"
    >
      <span class="sr-only">{t("assistant.you")}: </span>
      {props.text}
    </p>
  );
}

function PageLink(props: { path: string; asked?: string }) {
  const page = () => locate(props.path).page;
  const asksForDesign = () => page()?.chatPage === "theme" && Boolean(props.asked);
  return (
    <A
      href={asksForDesign() ? "/themes/edit" : props.path}
      class={buttonClass({ size: "small" })}
      onClick={() => asksForDesign() && setDesignRequest(props.asked)}
    >
      <Show when={page()} fallback={props.path}>
        {(p) => t(p().label)}
      </Show>
    </A>
  );
}

export function Reply(props: {
  message: AssistantMessage;
  asked?: string;
  last: boolean;
  onAgain: () => void;
}) {
  const reply = () => props.message.reply;
  const awaited = reply().status === "pending";
  const text = () => {
    const r = reply();
    return r.status === "done" ? r.text : undefined;
  };
  const error = () => {
    const r = reply();
    return r.status === "failed" ? r.error : undefined;
  };
  return (
    <div class="flex min-w-0 flex-col gap-3">
      <Show when={reply().status === "pending"}>
        <Working text={t("assistant.working")} />
      </Show>
      <Show when={text()}>
        {(plain) => (
          <div class="flex flex-col gap-2 text-sm break-words">
            <span class="sr-only">{t("assistant.title")}:</span>
            <For each={replyBlocks(plain())}>
              {(block) =>
                block.kind === "paragraph" ? (
                  <p>{block.text}</p>
                ) : (
                  <ul class="ml-4 flex list-disc flex-col gap-1">
                    <For each={block.items}>{(item) => <li>{item}</li>}</For>
                  </ul>
                )
              }
            </For>
          </div>
        )}
      </Show>
      <Show when={error()}>
        {(code) => (
          <Alert
            tone="warning"
            actions={props.last && <Button onClick={props.onAgain}>{t("assistant.again")}</Button>}
          >
            {t(`assistant.failed_${code()}`)}{" "}
            <Show when={code() === "ai_quota_exceeded"}>
              <UsageLink />
            </Show>
          </Alert>
        )}
      </Show>
      <For each={props.message.prepared}>
        {(p) =>
          p.kind === "proposal" ? (
            <ProposalCard id={p.id} awaited={awaited} onAgain={props.onAgain} />
          ) : (
            <PlanCard id={p.id} awaited={awaited} onAgain={props.onAgain} />
          )
        }
      </For>
      <Show when={props.message.links.length > 0}>
        <div class="flex flex-wrap gap-2">
          <For each={props.message.links}>
            {(link) => <PageLink path={link.path} asked={props.asked} />}
          </For>
        </div>
      </Show>
    </div>
  );
}
