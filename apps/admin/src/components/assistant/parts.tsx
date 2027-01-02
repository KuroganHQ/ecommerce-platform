import { Alert, Badge, Button, Card, linkClass, type Tone } from "@platform/ui";
import { A } from "@solidjs/router";
import { createEffect, type JSX, Show } from "solid-js";
import { errorMessage, t } from "../../i18n/index.ts";
import type { BulkPlan } from "../../lib/ai.ts";
import { ApiError } from "../../lib/api.ts";
import { announce } from "../../lib/assistant.ts";

const TONES = {
  pending: "info",
  ready: "turn",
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

export const failureReason = (code: string): string =>
  /^[a-z_]+$/.test(code) ? errorMessage(new ApiError(422, code)) : code;

export const planFailure = (code: string): string => `${t("ai.rejected")}. ${failureReason(code)}`;

export const planResult = ({ progress: { done = 0, skipped = 0 } }: BulkPlan): string =>
  t("ai.applied", { done, skipped });

export function Failure(props: {
  code: string;
  wrap?: (reason: string) => string;
  onAgain?: () => void;
}) {
  const reason = () => failureReason(props.code);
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

export function announceOutcome(
  status: () => string | undefined,
  failure: () => string,
  awaited: boolean,
): void {
  let waiting = awaited;
  createEffect(() => {
    const now = status();
    if (now === "pending") waiting = true;
    if (!now || now === "pending" || !waiting) return;
    waiting = false;
    if (now === "ready") announce(t("assistant.ready"));
    if (now === "failed" || now === "rejected") announce(failure());
  });
}
