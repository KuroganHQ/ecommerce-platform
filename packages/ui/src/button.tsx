import { Button as KButton } from "@kobalte/core/button";
import { Tooltip as KTooltip } from "@kobalte/core/tooltip";
import { type ComponentProps, type JSX, mergeProps, Show, splitProps } from "solid-js";
import { Icon, type IconName } from "./icon.tsx";
import { Spinner } from "./states.tsx";

/** `confirm` for the one primary action, `danger` for destructive ones. */
export type ButtonVariant = "default" | "confirm" | "danger";
/** Emphasis: primary = filled, secondary = outlined, tertiary = no chrome until hover. */
export type ButtonCategory = "primary" | "secondary" | "tertiary";
export type ButtonSize = "small" | "medium";

export interface ButtonStyle {
  variant?: ButtonVariant;
  category?: ButtonCategory;
  size?: ButtonSize;
  /** Square button that only holds an icon (give it an `aria-label`). */
  iconOnly?: boolean;
  /** Full width. */
  block?: boolean;
}

// Filled/outlined buttons grey out when disabled; tertiary ones keep no chrome (only muted text).
const filledDisabled = "disabled:border-border disabled:bg-subtle";

// No colour transitions: state changes are instant (and axe never samples a half-faded colour).
const base =
  "inline-flex shrink-0 items-center justify-center gap-2 whitespace-nowrap rounded-md border font-semibold " +
  "disabled:text-faint-foreground aria-[pressed=true]:border-primary " +
  "aria-[pressed=true]:bg-accent-50 aria-[pressed=true]:text-accent-700";

const styles: Record<ButtonVariant, Record<ButtonCategory, string>> = {
  default: {
    primary: `border-border-strong bg-card text-foreground not-disabled:hover:border-input not-disabled:hover:bg-subtle not-disabled:active:bg-neutral-50 ${filledDisabled}`,
    secondary: `border-border-strong bg-card text-foreground not-disabled:hover:border-input not-disabled:hover:bg-subtle not-disabled:active:bg-neutral-50 ${filledDisabled}`,
    tertiary:
      "border-transparent text-accent-700 not-disabled:hover:bg-muted not-disabled:active:bg-muted",
  },
  confirm: {
    primary: `border-primary bg-primary text-primary-foreground hover:border-primary-hover hover:bg-primary-hover ${filledDisabled}`,
    secondary: `border-primary bg-card text-accent-700 hover:bg-accent-50 ${filledDisabled}`,
    tertiary: "border-transparent text-accent-700 not-disabled:hover:bg-muted",
  },
  danger: {
    primary: `border-error-600 bg-error-600 text-danger-foreground hover:brightness-95 ${filledDisabled}`,
    secondary: `border-error-600 bg-card text-error-700 hover:bg-error-50 ${filledDisabled}`,
    tertiary: "border-transparent text-error-700 not-disabled:hover:bg-error-50",
  },
};

const quietIcon =
  "border-transparent text-muted-foreground not-disabled:hover:bg-muted not-disabled:hover:text-foreground";

export const tooltipClass =
  "z-[70] max-w-64 rounded-sm bg-toast px-2.5 py-1.5 text-xs text-toast-foreground";

/** Class list for button-looking elements (e.g. router links styled as buttons). */
export function buttonClass(style: ButtonStyle = {}, extra = ""): string {
  const small = style.size === "small";
  const size = style.iconOnly
    ? small
      ? "size-control-sm text-sm"
      : "size-control text-sm"
    : small
      ? "min-h-control-sm px-3 text-xs"
      : "min-h-control px-4 text-sm";
  const look = styles[style.variant ?? "default"][style.category ?? "primary"];
  const quiet = style.iconOnly && style.category === "tertiary" && style.variant !== "danger";
  return [base, quiet ? quietIcon : look, size, style.block ? "w-full" : "", extra].join(" ");
}

export interface ButtonProps extends Omit<ComponentProps<"button">, "type">, ButtonStyle {
  type?: "button" | "submit" | "reset";
  /** Shows a spinner and disables the button; the label stays for screen readers. */
  loading?: boolean;
  /** Leading icon. */
  icon?: IconName;
  /** Toggle state (sets `aria-pressed`), e.g. in a button group used as a filter. */
  selected?: boolean;
  tooltipPlacement?: "top" | "bottom" | "right" | "left";
}

/** An `iconOnly` button shows its `aria-label` as a tooltip on hover and keyboard focus. */
export function Button(props: ButtonProps) {
  const [local, rest] = splitProps(props, [
    "tooltipPlacement",
    "variant",
    "category",
    "size",
    "iconOnly",
    "block",
    "loading",
    "icon",
    "selected",
    "class",
    "children",
  ]);
  const look = mergeProps(rest, {
    get disabled() {
      return rest.disabled || local.loading;
    },
    get class() {
      return buttonClass(local, local.class);
    },
  });
  const content = () => (
    <>
      <Show
        when={local.loading}
        fallback={<Show when={local.icon}>{(name) => <Icon name={name()} />}</Show>}
      >
        <Spinner size="sm" />
      </Show>
      {local.children}
    </>
  );
  return (
    <Show
      when={local.iconOnly && rest["aria-label"]}
      fallback={
        <KButton
          type="button"
          aria-pressed={local.selected}
          aria-busy={local.loading || undefined}
          {...look}
        >
          {content()}
        </KButton>
      }
    >
      <KTooltip placement={local.tooltipPlacement ?? "bottom"} openDelay={300} gutter={6}>
        <KTooltip.Trigger
          as={KButton}
          type="button"
          aria-pressed={local.selected}
          aria-busy={local.loading || undefined}
          {...look}
        >
          {content()}
        </KTooltip.Trigger>
        <KTooltip.Portal>
          <KTooltip.Content class={tooltipClass}>{rest["aria-label"]}</KTooltip.Content>
        </KTooltip.Portal>
      </KTooltip>
    </Show>
  );
}

/** Joined buttons: related actions or a small toggle set. */
export function ButtonGroup(props: { label?: string; children: JSX.Element; class?: string }) {
  return (
    <fieldset
      aria-label={props.label}
      class={`inline-flex [&>*:not(:first-child)]:-ml-px [&>*:not(:first-child)]:rounded-l-none [&>*:not(:last-child)]:rounded-r-none [&>*:focus-visible]:z-10 ${props.class ?? ""}`}
    >
      {props.children}
    </fieldset>
  );
}
