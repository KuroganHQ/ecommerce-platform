import { createSignal, type JSX, onCleanup, onMount, Show, splitProps } from "solid-js";
import { focusable } from "./overlay.tsx";

export const tableClass =
  "relative w-full border-collapse text-sm [&_tbody_tr]:border-b [&_tbody_tr]:border-border [&_tbody_tr:last-child]:border-b-0 " +
  "[&_thead_tr]:border-b [&_thead_tr]:border-border [&_tr>:first-child]:pl-4 [&_tr>:last-child]:pr-4 " +
  "sm:[&_tr>:first-child]:pl-5 sm:[&_tr>:last-child]:pr-5";
const stickyNames =
  "[&_thead_th]:sticky [&_thead_th]:top-0 [&_thead_th]:z-20 [&_thead_th]:bg-background [&_thead_th]:shadow-[inset_0_-1px_0_var(--border)]";
export const tdClass = "h-row px-3 py-2.5 align-middle";

const scrollbarClass =
  "sticky bottom-(--bottom-bar,0px) z-20 h-3 overflow-x-auto overflow-y-hidden bg-background [&::-webkit-scrollbar]:h-3 " +
  "[&::-webkit-scrollbar-thumb]:rounded-full [&::-webkit-scrollbar-thumb]:border-3 [&::-webkit-scrollbar-thumb]:border-solid " +
  "[&::-webkit-scrollbar-thumb]:border-transparent [&::-webkit-scrollbar-thumb]:bg-input [&::-webkit-scrollbar-thumb]:bg-clip-padding " +
  "[&::-webkit-scrollbar-thumb:hover]:bg-input-hover supports-[not_selector(::-webkit-scrollbar)]:[scrollbar-width:thin]";

export function ScrollX(props: {
  children: JSX.Element;
  "aria-label"?: string;
  "aria-labelledby"?: string;
}) {
  let view!: HTMLDivElement;
  let bar: HTMLDivElement | undefined;
  const [width, setWidth] = createSignal(0);
  const [stop, setStop] = createSignal(false);
  onMount(() => {
    const size = new ResizeObserver(() => {
      const wide = view.scrollWidth > view.clientWidth + 1;
      setWidth(wide ? view.scrollWidth : 0);
      setStop(
        wide && !Array.from(view.querySelectorAll(focusable)).some((el) => el.checkVisibility()),
      );
    });
    size.observe(view);
    for (const child of view.children) size.observe(child);
    onCleanup(() => size.disconnect());
  });
  return (
    <div class="min-w-0">
      <div
        ref={view}
        {...(stop()
          ? {
              role: "group",
              "aria-label": props["aria-label"],
              "aria-labelledby": props["aria-labelledby"],
              tabindex: 0,
            }
          : {})}
        classList={{ "overflow-x-auto [scrollbar-width:none]": width() > 0 }}
        onScroll={() => {
          if (bar) bar.scrollLeft = view.scrollLeft;
        }}
      >
        {props.children}
      </div>
      <Show when={width() > 0}>
        <div
          ref={bar}
          aria-hidden="true"
          tabindex={-1}
          class={scrollbarClass}
          onScroll={(e) => {
            view.scrollLeft = e.currentTarget.scrollLeft;
          }}
        >
          <div class="h-px" style={{ width: `${width()}px` }} />
        </div>
      </Show>
    </div>
  );
}

export function Table(props: JSX.HTMLAttributes<HTMLTableElement> & { stickyNames?: boolean }) {
  const [own, rest] = splitProps(props, ["class", "stickyNames"]);
  return (
    <ScrollX aria-label={props["aria-label"]} aria-labelledby={props["aria-labelledby"]}>
      <table
        {...rest}
        class={`${tableClass} ${own.stickyNames ? stickyNames : ""} ${own.class ?? ""}`}
      />
    </ScrollX>
  );
}

/** Table header cell. */
export function Th(props: { children?: JSX.Element; class?: string; srOnly?: boolean }) {
  return (
    <th
      scope="col"
      class={`h-11 px-3 text-left align-middle text-xs font-medium text-muted-foreground ${props.class ?? ""}`}
    >
      <Show when={props.srOnly} fallback={props.children}>
        <span class="sr-only">{props.children}</span>
      </Show>
    </th>
  );
}
