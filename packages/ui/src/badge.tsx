import { type JSX, Show } from "solid-js";
import { Icon, type IconName } from "./icon.tsx";

/**
 * Each hue has one meaning (packages/config/tailwind/theme.css). `turn` is yellow: the merchant
 * has to do something. `warning` is orange: be careful, nothing waits.
 */
export type Tone = "success" | "warning" | "error" | "info" | "neutral" | "turn";

const tones: Record<Tone, string> = {
  success: "bg-(--badge-success-bg) text-(--badge-success-fg)",
  warning: "bg-(--badge-warning-bg) text-(--badge-warning-fg)",
  error: "bg-(--badge-error-bg) text-(--badge-error-fg)",
  info: "bg-(--badge-info-bg) text-(--badge-info-fg)",
  neutral: "bg-(--badge-neutral-bg) text-(--badge-neutral-fg)",
  turn: "bg-(--badge-turn-bg) text-(--badge-turn-fg)",
};

/** A pill for a status or a count. Never interactive. */
export function Badge(props: { tone?: Tone; icon?: IconName; children?: JSX.Element }) {
  return (
    <span
      class={`inline-flex h-6 min-w-6 shrink-0 items-center justify-center gap-1 rounded-full px-2.5 text-xs font-semibold whitespace-nowrap ${tones[props.tone ?? "neutral"]}`}
    >
      <Show when={props.icon}>{(name) => <Icon name={name()} size={14} />}</Show>
      {props.children}
    </span>
  );
}
