import type { JSX } from "solid-js";

export function SaveBar(props: { children: JSX.Element }) {
  return (
    <div class="sticky bottom-0 z-10 flex flex-wrap items-center gap-2 border-t border-border bg-background py-3">
      {props.children}
    </div>
  );
}
