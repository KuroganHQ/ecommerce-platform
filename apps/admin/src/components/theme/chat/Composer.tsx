import { Alert, Button, linkClass, TextField } from "@platform/ui";
import { A } from "@solidjs/router";
import { createSignal, Show } from "solid-js";
import { errorMessage, t } from "../../../i18n/index.ts";
import { useAiUsage } from "../../../lib/ai.ts";
import { ApiError } from "../../../lib/api.ts";
import { type Draft, Pictures } from "../../ThemeAiEditor.tsx";

export function Composer(props: {
  draft: Draft;
  setDraft: (change: (now: Draft) => Draft) => void;
  main: boolean;
  sending: boolean;
  waits: boolean;
  from: number | undefined;
  error: unknown;
  onSend: () => void;
  ref: (el: HTMLFormElement) => void;
}) {
  const usage = useAiUsage();
  const [uploading, setUploading] = createSignal(false);
  const off = () => props.sending || props.waits;
  const ready = () => Boolean(props.draft.prompt.trim()) && !off() && !uploading();
  const overLimit = () =>
    props.error instanceof ApiError && props.error.code === "ai_quota_exceeded";
  const left = () => {
    const u = usage.data;
    if (!u?.tokens_quota) return undefined;
    const share = Math.max(0, 1 - u.tokens_used / u.tokens_quota);
    return new Intl.NumberFormat(undefined, { style: "percent" }).format(share);
  };
  const send = () => ready() && props.onSend();
  return (
    <form
      ref={props.ref}
      class="flex flex-col gap-2"
      onSubmit={(e) => {
        e.preventDefault();
        send();
      }}
      onKeyDown={(e) => {
        if (e.key !== "Enter" || e.shiftKey || e.isComposing) return;
        if (!(e.target instanceof HTMLTextAreaElement)) return;
        e.preventDefault();
        send();
      }}
    >
      <Show when={props.error}>
        <Alert tone="error">
          {errorMessage(props.error)}{" "}
          <Show when={overLimit()}>
            <A href="/settings/ai" class={linkClass}>
              {t("ai.seeUsage")}
            </A>
          </Show>
        </Alert>
      </Show>
      <Show when={props.from}>
        {(number) => (
          <p class="text-xs text-muted-foreground">
            {t("themes.chat.fromWish", { number: number() })}
          </p>
        )}
      </Show>
      <TextField
        label={t("themes.chat.wish")}
        hideLabel
        multiline
        rows={2}
        inputClass="min-h-14"
        maxLength={4000}
        placeholder={t("themes.chat.placeholder")}
        value={props.draft.prompt}
        onChange={(prompt) => props.setDraft((d) => ({ ...d, prompt }))}
      />
      <div class="flex items-end justify-between gap-2">
        <Pictures
          compact
          pictures={props.draft.pictures}
          setPictures={(change) => props.setDraft((d) => ({ ...d, pictures: change(d.pictures) }))}
          off={off()}
          onUploading={setUploading}
        />
        <Button
          type="submit"
          icon="send"
          variant={props.main ? "confirm" : "default"}
          loading={props.sending}
          disabled={!ready()}
        >
          {t("themes.chat.send")}
        </Button>
      </div>
      <Show when={left()}>
        {(share) => (
          <p class="text-xs text-muted-foreground">
            {t("themes.chat.budget", { share: share() })}{" "}
            <A href="/settings/ai" class={linkClass}>
              {t("ai.seeUsage")}
            </A>
          </p>
        )}
      </Show>
    </form>
  );
}
