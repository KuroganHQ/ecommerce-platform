import { Dialog as KDialog } from "@kobalte/core/dialog";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { Tabs as KTabs } from "@kobalte/core/tabs";
import { Toast, toaster } from "@kobalte/core/toast";
import { Tooltip as KTooltip } from "@kobalte/core/tooltip";
import {
  createMemo,
  createSignal,
  For,
  type JSX,
  onCleanup,
  onMount,
  Show,
  splitProps,
} from "solid-js";
import { Portal } from "solid-js/web";
import type { Tone } from "./badge.tsx";
import { Button, type ButtonProps } from "./button.tsx";
import { Icon, type IconName } from "./icon.tsx";

const closeButtonClass =
  "grid size-control shrink-0 place-items-center rounded-md text-muted-foreground hover:bg-muted hover:text-foreground";

type ReturnFocus = () => HTMLElement | null | undefined;

const focusOnClose = (to: ReturnFocus | undefined) => () => {
  const target = to?.();
  if (!target) return;
  // Kobalte's menu focuses its trigger after this event, even when it is prevented.
  setTimeout(() => target.focus());
};

export interface DialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  /** Keep the title for assistive tech only (e.g. a search field that names itself). */
  hideTitle?: boolean;
  description?: string;
  /** Announce a description that changes while the dialog is open. */
  liveDescription?: boolean;
  children: JSX.Element;
  /** Footer actions (buttons): cancel first, the confirm/danger action last. */
  footer?: JSX.Element;
  size?: "sm" | "md";
  /** `top` keeps the first line in place while the content below it grows. */
  placement?: "center" | "top";
  /** Localised label of the header's close (X) button; the button is omitted without it. */
  closeLabel?: string;
  returnFocus?: ReturnFocus;
}

const focusable =
  "a[href], button:enabled, input:enabled, select:enabled, textarea:enabled, summary, [tabindex='0']";

/** The body is a tab stop only while it scrolls and nothing in it takes the focus. */
function DialogBody(props: { label: string; scrolls: boolean; children: JSX.Element }) {
  let body!: HTMLDivElement;
  let content!: HTMLDivElement;
  const [stop, setStop] = createSignal(false);
  onMount(() => {
    const check = () =>
      setStop(
        body === document.activeElement ||
          (props.scrolls &&
            body.scrollHeight > body.clientHeight &&
            !Array.from(content.querySelectorAll(focusable)).some((el) => el.checkVisibility())),
      );
    const size = new ResizeObserver(check);
    size.observe(body);
    size.observe(content);
    const changes = new MutationObserver(check);
    changes.observe(content, { subtree: true, childList: true, attributeFilter: ["disabled"] });
    onCleanup(() => {
      size.disconnect();
      changes.disconnect();
    });
  });
  return (
    <div
      ref={body}
      {...(stop() ? { role: "group", "aria-label": props.label, tabindex: 0 } : {})}
      classList={{ "relative min-h-0 overflow-y-auto": props.scrolls }}
    >
      <div
        ref={content}
        class="flex flex-col gap-4 px-5 py-2 empty:hidden sm:px-6"
        classList={{ "pb-5 sm:pb-6": !props.scrolls }}
      >
        {props.children}
      </div>
    </div>
  );
}

/** Modal: focus trap, Escape closes, labelled by its title (Kobalte Dialog). */
export function Dialog(props: DialogProps) {
  return (
    <KDialog open={props.open} onOpenChange={props.onOpenChange}>
      <KDialog.Portal>
        <KDialog.Overlay class="fixed inset-0 z-40 bg-overlay" />
        <div
          class="fixed inset-0 z-50 grid justify-items-center overflow-y-auto p-4"
          classList={{
            "items-start pt-[8vh]": props.placement === "top",
            "items-center": props.placement !== "top",
          }}
        >
          <KDialog.Content
            onCloseAutoFocus={focusOnClose(props.returnFocus)}
            class="flex w-full flex-col rounded-xl bg-card shadow-overlay"
            classList={{
              "max-w-lg": props.size === "sm",
              "max-w-2xl": props.size !== "sm",
              "max-h-[calc(100dvh-2rem)]": !!props.footer,
            }}
          >
            <div
              class={props.hideTitle ? "sr-only" : "flex items-start gap-3 px-5 pt-5 pb-3 sm:px-6"}
            >
              <div class="flex min-w-0 flex-1 flex-col gap-1.5 pt-1">
                <KDialog.Title class="text-lg font-bold tracking-tight text-heading">
                  {props.title}
                </KDialog.Title>
                <Show when={props.description}>
                  <KDialog.Description
                    aria-live={props.liveDescription ? "polite" : undefined}
                    class="text-sm text-muted-foreground"
                  >
                    {props.description}
                  </KDialog.Description>
                </Show>
              </div>
              <Show when={props.closeLabel}>
                <KDialog.CloseButton aria-label={props.closeLabel} class={closeButtonClass}>
                  <Icon name="close" />
                </KDialog.CloseButton>
              </Show>
            </div>
            <DialogBody label={props.title} scrolls={!!props.footer}>
              {props.children}
            </DialogBody>
            <Show when={props.footer}>
              <div class="flex flex-wrap justify-end gap-2 px-5 pt-3 pb-5 sm:px-6">
                {props.footer}
              </div>
            </Show>
          </KDialog.Content>
        </div>
      </KDialog.Portal>
    </KDialog>
  );
}

export interface ConfirmProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  liveDescription?: boolean;
  confirmLabel: string;
  cancelLabel: string;
  onConfirm: () => void;
  pending?: boolean;
  danger?: boolean;
  returnFocus?: ReturnFocus;
}

export function ConfirmDialog(props: ConfirmProps) {
  return (
    <Dialog
      open={props.open}
      onOpenChange={props.onOpenChange}
      title={props.title}
      description={props.description}
      liveDescription={props.liveDescription}
      size="sm"
      returnFocus={props.returnFocus}
      footer={
        <>
          <Button onClick={() => props.onOpenChange(false)}>{props.cancelLabel}</Button>
          <Button
            variant={props.danger ? "danger" : "confirm"}
            loading={props.pending}
            onClick={() => props.onConfirm()}
          >
            {props.confirmLabel}
          </Button>
        </>
      }
    >
      {null}
    </Dialog>
  );
}

export interface DrawerProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  /** Keep the title for assistive tech only (e.g. a navigation drawer). */
  hideTitle?: boolean;
  closeLabel: string;
  side?: "left" | "right";
  children: JSX.Element;
  returnFocus?: ReturnFocus;
}

/** A modal side panel for secondary content or small-screen navigation. */
export function Drawer(props: DrawerProps) {
  return (
    <KDialog open={props.open} onOpenChange={props.onOpenChange}>
      <KDialog.Portal>
        <KDialog.Overlay class="fixed inset-0 z-40 bg-overlay" />
        <KDialog.Content
          onCloseAutoFocus={focusOnClose(props.returnFocus)}
          class="fixed inset-y-0 z-50 flex w-80 max-w-[calc(100vw-3rem)] flex-col bg-ground shadow-overlay outline-none"
          classList={{ "left-0": props.side !== "right", "right-0": props.side === "right" }}
        >
          <div
            class="flex items-center justify-between gap-2"
            classList={{
              "px-3 pt-3": !props.hideTitle,
              "absolute top-3 right-3 z-10": props.hideTitle,
            }}
          >
            <KDialog.Title
              class={props.hideTitle ? "sr-only" : "text-base font-semibold text-heading"}
            >
              {props.title}
            </KDialog.Title>
            <KDialog.CloseButton aria-label={props.closeLabel} class={closeButtonClass}>
              <Icon name="close" />
            </KDialog.CloseButton>
          </div>
          <div class="min-h-0 flex-1 overflow-y-auto">{props.children}</div>
        </KDialog.Content>
      </KDialog.Portal>
    </KDialog>
  );
}

const toastIcons: Partial<Record<Tone, { name: IconName; class: string }>> = {
  success: { name: "check-circle", class: "text-(--badge-success-bg)" },
  error: { name: "error", class: "text-(--badge-error-bg)" },
  warning: { name: "warning", class: "text-(--badge-warning-bg)" },
};

/** Place once near the app root. */
export function ToastRegion(props: { label?: string }) {
  return (
    <Portal>
      <Toast.Region aria-label={props.label}>
        <Toast.List
          as="div"
          class="fixed bottom-[calc(var(--bottom-bar,0px)+1rem)] left-4 z-[60] flex w-96 max-w-[calc(100vw-2rem)] flex-col gap-2 outline-none"
        />
      </Toast.Region>
    </Portal>
  );
}

/** Toast (bottom-left); errors stay until dismissed, everything else for 5 s. */
export function showToast(opts: {
  title: string;
  description?: string;
  tone?: Tone;
  closeLabel: string;
}): number {
  const tone = opts.tone ?? "success";
  const icon = toastIcons[tone];
  return toaster.show((p) => (
    <Toast
      as="div"
      toastId={p.toastId}
      priority={tone === "error" ? "high" : "low"}
      persistent={tone === "error"}
      duration={5000}
      class="flex items-start gap-3 rounded-lg bg-toast py-3 pr-2 pl-4 text-toast-foreground shadow-overlay"
    >
      <Show when={icon}>{(i) => <Icon name={i().name} class={`mt-0.5 ${i().class}`} />}</Show>
      <div class="flex min-w-0 flex-1 flex-col gap-0.5 py-0.5">
        <Toast.Title class="text-sm font-semibold">{opts.title}</Toast.Title>
        <Show when={opts.description}>
          <Toast.Description class="text-sm opacity-80">{opts.description}</Toast.Description>
        </Show>
      </div>
      <Toast.CloseButton
        class="grid size-control-sm shrink-0 place-items-center rounded-md hover:bg-current/15"
        aria-label={opts.closeLabel}
      >
        <Icon name="close" />
      </Toast.CloseButton>
    </Toast>
  ));
}

export interface TabItem {
  value: string;
  label: JSX.Element;
  /** Counter after the label. */
  count?: number;
  content?: () => JSX.Element;
}

/** Keyboard-navigable tabs (arrow keys) with the panel labelled by its tab. */
export function Tabs(props: {
  items: readonly TabItem[];
  value?: string;
  onChange?: (value: string) => void;
  label: string;
  /**
   * One panel for every tab, in place of each `content`: it stays mounted when the tab changes. While
   * there is only one tab, it is not shown.
   */
  panel?: () => JSX.Element;
}) {
  const [mounted, setMounted] = createSignal<readonly string[]>([]);
  const value = createMemo<string | undefined>(
    (shown) => (!props.value || mounted().includes(props.value) ? props.value : shown),
    props.value,
  );
  return (
    <KTabs value={value()} onChange={props.onChange} class="flex flex-col gap-4">
      <KTabs.List
        aria-label={props.label}
        class={`relative flex-wrap gap-1.5 ${props.panel && props.items.length < 2 ? "hidden" : "flex"}`}
      >
        <For each={props.items}>
          {(item) => {
            onMount(() => setMounted((all) => [...all, item.value]));
            onCleanup(() => setMounted((all) => all.filter((v) => v !== item.value)));
            return (
              <KTabs.Trigger
                value={item.value}
                class="group inline-flex h-control shrink-0 items-center gap-1.5 rounded-full px-3.5 text-sm font-semibold text-muted-foreground
                not-data-[selected]:hover:bg-muted not-data-[selected]:hover:text-foreground data-[selected]:bg-heading data-[selected]:text-ground"
              >
                {item.label}
                <Show when={item.count !== undefined}>
                  <span class="figures font-medium">{item.count}</span>
                </Show>
              </KTabs.Trigger>
            );
          }}
        </For>
      </KTabs.List>
      <Show
        when={props.panel}
        fallback={
          <For each={props.items}>
            {(item) => <KTabs.Content value={item.value}>{item.content?.()}</KTabs.Content>}
          </For>
        }
      >
        {(panel) => (
          <KTabs.Content forceMount value={value() ?? ""}>
            {panel()()}
          </KTabs.Content>
        )}
      </Show>
    </KTabs>
  );
}

export interface MenuItem {
  label: string;
  onSelect: () => void;
  disabled?: boolean;
  icon?: IconName;
  /** Destructive action (red text); keep it last. */
  danger?: boolean;
  /** Draw a divider above this item (groups). */
  separatorBefore?: boolean;
}

export const menuPanelClass =
  "z-50 min-w-48 max-w-80 rounded-lg border border-border bg-card p-1.5 shadow-overlay outline-none";
export const menuItemClass =
  "flex min-h-control cursor-default items-center gap-2.5 rounded-sm px-2.5 text-sm font-medium text-foreground outline-none " +
  "data-[highlighted]:bg-muted data-[disabled]:text-faint-foreground";

/** A button that opens a menu of actions (arrows, typeahead, Escape). */
export function Menu(props: {
  trigger: JSX.Element;
  triggerLabel: string;
  items: readonly MenuItem[];
  header?: JSX.Element;
  triggerClass?: string;
  placement?: "bottom-start" | "bottom-end" | "right-start" | "top-start";
  returnFocus?: ReturnFocus;
}) {
  return (
    <DropdownMenu modal={false} placement={props.placement ?? "bottom-end"} gutter={4}>
      <DropdownMenu.Trigger
        aria-label={props.triggerLabel}
        class={
          props.triggerClass ??
          "inline-flex h-control max-w-full items-center gap-2 rounded-md px-2.5 text-sm font-semibold text-foreground hover:bg-muted"
        }
      >
        {props.trigger}
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content
          data-kb-top-layer=""
          class={menuPanelClass}
          onCloseAutoFocus={focusOnClose(props.returnFocus)}
        >
          <Show when={props.header}>
            <div class="px-2.5 py-2 text-sm text-muted-foreground">{props.header}</div>
            <DropdownMenu.Separator class="-mx-1.5 my-1.5 border-border" />
          </Show>
          <For each={props.items}>
            {(item) => (
              <>
                <Show when={item.separatorBefore}>
                  <DropdownMenu.Separator class="-mx-1.5 my-1.5 border-border" />
                </Show>
                <DropdownMenu.Item
                  disabled={item.disabled}
                  onSelect={item.onSelect}
                  class={`${menuItemClass} ${item.danger ? "text-error-700" : ""}`}
                >
                  <Show when={item.icon}>
                    {(name) => <Icon name={name()} class="text-muted-foreground" />}
                  </Show>
                  {item.label}
                </DropdownMenu.Item>
              </>
            )}
          </For>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu>
  );
}

/** A button with a tooltip (hover and keyboard focus); mostly for icon-only buttons. */
export function TooltipButton(
  props: Omit<ButtonProps, "type"> & {
    tooltip: string;
    placement?: "top" | "bottom" | "right" | "left";
  },
) {
  const [local, rest] = splitProps(props, ["tooltip", "placement"]);
  return (
    <KTooltip placement={local.placement ?? "bottom"} openDelay={300} gutter={6}>
      <KTooltip.Trigger as={Button} {...rest} />
      <KTooltip.Portal>
        <KTooltip.Content class="z-[70] max-w-64 rounded-sm bg-toast px-2.5 py-1.5 text-xs text-toast-foreground">
          {local.tooltip}
        </KTooltip.Content>
      </KTooltip.Portal>
    </KTooltip>
  );
}
