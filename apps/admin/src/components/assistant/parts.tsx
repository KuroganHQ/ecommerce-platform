import { Alert, Badge, Button, Card, linkClass, type Tone } from "@platform/ui";
import { A } from "@solidjs/router";
import { createEffect, type JSX, Show } from "solid-js";
import { errorMessage, t } from "../../i18n/index.ts";
import { ApiError } from "../../lib/api.ts";
import { announce } from "../../lib/assistant.ts";

const TONES = {
  pending: "info",
  ready: "warning",
  accepted: "success",
  discarded: "neutral",
  failed: "error",
  stale: "warning",
  applying: "info",
  applied: "success",
} as const satisfies Record<string, Tone>;

export function ChangeCard(props: {
  id: string;
  title: JSX.Element;
  status: keyof typeof TONES;
  children: JSX.Element;
}) {
  return (
    <Card
      labelledBy={`change-${props.id}`}
      title={props.title}
      actions={<Badge tone={TONES[props.status]}>{t(`assistant.status_${props.status}`)}</Badge>}
    >
      {props.children}
    </Card>
  );
}

export function UsageLink() {
  return (
    <A href="/settings/ai" class={linkClass}>
      {t("ai.seeUsage")}
    </A>
  );
}

export function Failure(props: {
  code: string;
  wrap?: (reason: string) => string;
  onAgain?: () => void;
}) {
  const reason = () =>
    /^[a-z_]+$/.test(props.code) ? errorMessage(new ApiError(422, props.code)) : props.code;
  return (
    <Alert
      tone="warning"
      actions={
        props.onAgain && <Button onClick={() => props.onAgain?.()}>{t("ai.askAgain")}</Button>
      }
    >
      {props.wrap?.(reason()) ?? reason()}{" "}
      <Show when={props.code === "ai_quota_exceeded"}>
        <UsageLink />
      </Show>
    </Alert>
  );
}

export function whenReady(status: () => string | undefined): void {
  let waiting = false;
  createEffect(() => {
    if (status() === "pending") waiting = true;
    if (status() !== "ready" || !waiting) return;
    waiting = false;
    announce(t("assistant.ready"));
  });
}
