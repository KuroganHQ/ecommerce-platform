import { Icon } from "@platform/ui";
import { Show } from "solid-js";
import { mediaUrl } from "../lib/config.ts";

/** A product's small picture beside its name (decorative), or a placeholder. */
export function ProductThumb(props: { image?: string | null }) {
  return (
    <span class="grid size-10 shrink-0 place-items-center overflow-hidden rounded-md border border-border bg-subtle text-muted-foreground">
      <Show when={props.image} fallback={<Icon name="package" />}>
        {(key) => (
          <img src={mediaUrl(key())} alt="" class="size-full object-cover" loading="lazy" />
        )}
      </Show>
    </span>
  );
}
