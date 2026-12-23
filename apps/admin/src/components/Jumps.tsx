import { Button } from "@platform/ui";
import { For } from "solid-js";

export interface Part {
  headingId: string;
  label: string;
}

export function Jumps(props: { label: string; to: readonly Part[] }) {
  const jump = (headingId: string) => {
    const heading = document.getElementById(headingId);
    heading?.closest("section")?.scrollIntoView();
    heading?.setAttribute("tabindex", "-1");
    heading?.focus({ preventScroll: true });
  };
  return (
    <nav aria-label={props.label} class="mb-4 flex flex-wrap gap-2 @4xl:hidden">
      <For each={props.to}>
        {(part) => (
          <Button size="small" onClick={() => jump(part.headingId)}>
            {part.label}
          </Button>
        )}
      </For>
    </nav>
  );
}
