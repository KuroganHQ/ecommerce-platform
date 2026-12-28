import { Button, Spinner } from "@platform/ui";
import { type JSX, Show } from "solid-js";

export function ActionButton(props: {
  onClick?: () => void;
  submit?: boolean;
  small?: boolean;
  off: boolean;
  pending: boolean;
  label?: string;
  children: JSX.Element;
}) {
  return (
    <Button
      type={props.submit ? "submit" : "button"}
      variant={props.submit ? "confirm" : "default"}
      size={props.small ? "small" : "medium"}
      aria-label={props.label}
      aria-disabled={props.off}
      aria-busy={props.pending}
      class={props.off && !props.pending ? "opacity-60" : ""}
      onClick={() => !props.off && props.onClick?.()}
    >
      <Show when={props.pending}>
        <Spinner size="sm" />
      </Show>
      {props.children}
    </Button>
  );
}
