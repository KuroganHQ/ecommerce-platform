import { type JSX, Show } from "solid-js";

/**
 * Styles for a plain `<table>`: quiet header, 1px row rules, 52px rows.
 * Wrap in `<div class="overflow-x-auto">`; inside a `Card padding="none"` it goes edge to edge.
 */
export const tableClass =
  "relative w-full border-collapse text-sm [&_tbody_tr]:border-b [&_tbody_tr]:border-border [&_tbody_tr:last-child]:border-b-0 " +
  "[&_thead_tr]:border-b [&_thead_tr]:border-border [&_tr>:first-child]:pl-4 [&_tr>:last-child]:pr-4 " +
  "sm:[&_tr>:first-child]:pl-5 sm:[&_tr>:last-child]:pr-5";
/** A long list: the column names stay at the top of the window. A scrolling wrapper switches that off. */
export const listTableClass = `${tableClass} [&_thead_th]:sticky [&_thead_th]:top-0 [&_thead_th]:z-20 [&_thead_th]:bg-background [&_thead_th]:shadow-[inset_0_-1px_0_var(--border)]`;
export const tdClass = "h-row px-3 py-2.5 align-middle";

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
