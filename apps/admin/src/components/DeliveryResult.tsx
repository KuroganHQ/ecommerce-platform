import { type JSX, Show } from "solid-js";
import { formatDateTime, plural, t } from "../i18n/index.ts";
import { failureReason } from "../lib/deliveries.ts";

interface Outcome {
  status: string;
  attempts: number;
  response_code?: number | null;
  last_error?: string | null;
  next_at?: string | null;
}

/** How one webhook or ad event ended: the state and the reason first, codes after them. */
export function DeliveryResult(props: { of: Outcome; badge: JSX.Element; children?: JSX.Element }) {
  const next = () => {
    const { status, next_at } = props.of;
    if (status === "dead") return t("deliveries.noMoreTries");
    if (next_at && (status === "retrying" || status === "pending"))
      return t("deliveries.nextTry", { at: formatDateTime(next_at) });
    return status === "retrying" && t("deliveries.triedAgain");
  };
  const facts = () =>
    [
      props.of.attempts > 1 && plural("deliveries.attempts", props.of.attempts),
      next(),
      props.of.response_code && t("deliveries.answered", { code: String(props.of.response_code) }),
    ]
      .filter(Boolean)
      .join(" · ");
  return (
    <>
      <span class="flex flex-wrap items-center gap-x-2 gap-y-1">
        {props.badge}
        <Show when={props.of.status !== "succeeded" && props.of.last_error}>
          {(error) => <span class="wrap-anywhere">{failureReason(error())}</span>}
        </Show>
      </span>
      <p class="figures mt-1 text-xs text-muted-foreground empty:hidden">{facts()}</p>
      {props.children}
    </>
  );
}
