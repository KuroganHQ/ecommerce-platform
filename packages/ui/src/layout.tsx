import { SegmentedControl as KSegmented } from "@kobalte/core/segmented-control";
import { For, type JSX, Show } from "solid-js";
import { Icon, type IconName } from "./icon.tsx";

/** Links: blue and underlined (axe link-in-text-block: colour alone is not enough). */
export const linkClass = "text-accent-700 underline underline-offset-2 hover:decoration-2";

/** Page title row: h1, optional description, actions on the right. */
export function PageHeading(props: {
  title: string;
  description?: JSX.Element;
  actions?: JSX.Element;
  /** Content above the title (e.g. a back link). */
  before?: JSX.Element;
}) {
  return (
    <header class="mb-5 flex flex-col gap-1">
      {props.before}
      <div class="flex flex-wrap items-start justify-between gap-x-4 gap-y-3">
        <div class="flex min-w-0 flex-col gap-1">
          <h1 class="text-2xl font-bold tracking-tight text-balance text-heading">{props.title}</h1>
          <Show when={props.description}>
            <p class="max-w-3xl text-sm text-muted-foreground">{props.description}</p>
          </Show>
        </div>
        <Show when={props.actions}>
          <div class="flex flex-wrap items-center gap-2">{props.actions}</div>
        </Show>
      </div>
    </header>
  );
}

export interface CardProps {
  /** Heading text (rendered as h2). */
  title?: JSX.Element;
  /** Item count shown after the title. */
  count?: number;
  countIcon?: IconName;
  description?: JSX.Element;
  /** Header actions, e.g. a small "Add" button. */
  actions?: JSX.Element;
  footer?: JSX.Element;
  children: JSX.Element;
  /** Body padding; use "none" when the body is a full-bleed table. */
  padding?: "none" | "normal";
  class?: string;
  id?: string;
  /**
   * Makes the card a `region` named by its own title: the title heading gets this id and the
   * card `aria-labelledby` it.
   */
  labelledBy?: string;
  /** Makes the card a `region` with this name (when the title is not the right name). */
  "aria-label"?: string;
}

/** A white box with a title, count and actions, a body and an optional footer. */
export function Card(props: CardProps) {
  const hasHeader = () => props.title !== undefined || props.actions !== undefined;
  return (
    <section
      id={props.id}
      aria-labelledby={props.labelledBy}
      aria-label={props["aria-label"]}
      class={`flex min-w-0 flex-col overflow-clip rounded-lg border border-border bg-background ${props.class ?? ""}`}
    >
      <Show when={hasHeader()}>
        <div class="flex min-h-14 flex-wrap items-center justify-between gap-x-3 gap-y-2 px-4 py-3 sm:px-5">
          <div class="flex min-w-0 flex-col gap-0.5">
            <div class="flex items-center gap-3">
              <Show when={props.title !== undefined}>
                <h2 id={props.labelledBy} class="text-base font-semibold text-heading">
                  {props.title}
                </h2>
              </Show>
              <Show when={props.count !== undefined}>
                <span class="figures inline-flex items-center gap-1 text-sm text-muted-foreground">
                  <Show when={props.countIcon}>{(name) => <Icon name={name()} />}</Show>
                  {props.count}
                </span>
              </Show>
            </div>
            <Show when={props.description}>
              <p class="text-sm text-muted-foreground">{props.description}</p>
            </Show>
          </div>
          <Show when={props.actions}>
            <div class="flex flex-wrap items-center gap-2">{props.actions}</div>
          </Show>
        </div>
      </Show>
      <div
        class="flex-1"
        classList={{
          "px-4 pb-4 sm:px-5 sm:pb-5": props.padding !== "none",
          "pt-4 sm:pt-5": props.padding !== "none" && !hasHeader(),
          "border-t border-border": props.padding === "none" && hasHeader(),
          "border-b border-border": props.footer !== undefined,
        }}
      >
        {props.children}
      </div>
      <Show when={props.footer}>
        <div class="flex flex-wrap items-center gap-2 px-4 py-3 sm:px-5">{props.footer}</div>
      </Show>
    </section>
  );
}

export interface BreadcrumbItem {
  label: string;
  href?: string;
}

/**
 * The way to this page. Items with `href` are plain links (the router intercepts them); a last item
 * without `href` is the current page.
 */
export function Breadcrumb(props: { label: string; items: readonly BreadcrumbItem[] }) {
  return (
    <nav aria-label={props.label} class="min-w-0">
      <ol class="flex min-w-0 items-center gap-1.5 text-xs">
        <For each={props.items}>
          {(item, i) => {
            const last = () => i() === props.items.length - 1;
            return (
              <li class="flex min-w-0 items-center gap-1.5">
                <Show when={i() > 0}>
                  <span aria-hidden="true" class="text-faint-foreground">
                    /
                  </span>
                </Show>
                <Show
                  when={item.href}
                  fallback={
                    <span
                      class="truncate"
                      classList={{ "text-foreground": last(), "text-muted-foreground": !last() }}
                      aria-current={last() ? "page" : undefined}
                    >
                      {item.label}
                    </span>
                  }
                >
                  <a
                    href={item.href}
                    class="truncate rounded-sm text-muted-foreground hover:text-heading hover:underline max-md:-my-3.25 max-md:py-3.25"
                  >
                    {item.label}
                  </a>
                </Show>
              </li>
            );
          }}
        </For>
      </ol>
    </nav>
  );
}

const avatarHues = [
  "bg-info-50 text-info-700",
  "bg-success-50 text-success-700",
  "bg-warning-50 text-warning-700",
  "bg-error-50 text-error-700",
  "bg-neutral-50 text-neutral-700",
];

const avatarSizes = { 16: "size-4 text-[0.5rem]", 24: "size-6 text-xs", 32: "size-8 text-sm" };

/** Image, or the first letter on a hue derived from the name. Decorative. */
export function Avatar(props: {
  name: string;
  src?: string;
  size?: 16 | 24 | 32;
  shape?: "circle" | "square";
}) {
  const hue = () => {
    let h = 0;
    for (const ch of props.name) h = (h * 31 + (ch.codePointAt(0) ?? 0)) % 997;
    return avatarHues[h % avatarHues.length];
  };
  const box = () =>
    `${avatarSizes[props.size ?? 24]} ${props.shape === "square" ? "rounded-md" : "rounded-full"} shrink-0`;
  return (
    <Show
      when={props.src}
      fallback={
        <span
          aria-hidden="true"
          class={`${box()} ${hue()} grid place-items-center font-semibold uppercase`}
        >
          {props.name.trim().charAt(0) || "?"}
        </span>
      }
    >
      {(src) => <img src={src()} alt="" class={`${box()} object-cover`} />}
    </Show>
  );
}

/**
 * Native disclosure (details/summary) with a chevron. `open` sets the state
 * (controlled when paired with `onToggle`); `onToggle` reports every open/close, e.g. to load
 * the body lazily.
 */
export function Collapse(props: {
  summary: JSX.Element;
  children: JSX.Element;
  open?: boolean;
  onToggle?: (open: boolean) => void;
  class?: string;
}) {
  return (
    <details
      open={props.open}
      onToggle={(e) => props.onToggle?.(e.currentTarget.open)}
      class={`group ${props.class ?? ""}`}
    >
      <summary class="flex min-h-control cursor-pointer list-none items-center gap-1.5 rounded-md text-sm font-semibold text-heading [&::-webkit-details-marker]:hidden">
        <Icon
          name="chevron-right"
          class="text-muted-foreground transition-transform group-open:rotate-90"
        />
        {props.summary}
      </summary>
      <div class="pt-2 pl-6">{props.children}</div>
    </details>
  );
}

export interface SegmentOption {
  value: string;
  label: string;
  disabled?: boolean;
}

/** Pick one of 2-5 views/filters (a radio group underneath). */
export function SegmentedControl(props: {
  label: string;
  options: readonly SegmentOption[];
  value: string;
  onChange: (value: string) => void;
  hideLabel?: boolean;
}) {
  return (
    <KSegmented
      value={props.value}
      onChange={props.onChange}
      class="flex flex-col gap-2"
      orientation="horizontal"
    >
      <KSegmented.Label class={props.hideLabel ? "sr-only" : "text-sm font-semibold text-heading"}>
        {props.label}
      </KSegmented.Label>
      <div
        role="presentation"
        class="inline-flex w-fit max-w-full flex-wrap rounded-md bg-track p-1"
      >
        <For each={props.options}>
          {(o) => (
            <KSegmented.Item value={o.value} disabled={o.disabled} class="relative">
              <KSegmented.ItemInput class="peer" />
              <KSegmented.ItemLabel
                class="flex h-[calc(var(--control-h)-0.5rem)] cursor-pointer items-center rounded-sm px-3 text-sm font-semibold text-muted-foreground hover:text-foreground
                  peer-focus-visible:outline-3 peer-focus-visible:outline-ring data-[checked]:bg-nav-current
                  data-[checked]:text-heading data-[checked]:shadow-raised data-[disabled]:cursor-not-allowed data-[disabled]:text-faint-foreground"
              >
                {o.label}
              </KSegmented.ItemLabel>
            </KSegmented.Item>
          )}
        </For>
      </div>
    </KSegmented>
  );
}
