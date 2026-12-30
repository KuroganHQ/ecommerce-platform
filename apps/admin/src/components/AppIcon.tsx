import { Icon } from "@platform/ui";
import { Show } from "solid-js";
import { type AppCategory, CATEGORY_ICONS } from "../lib/apps.ts";

export const AppIcon = (props: { picture?: string; category: AppCategory; large?: boolean }) => (
  <span
    class={`grid shrink-0 place-items-center overflow-hidden rounded-md border border-border bg-subtle text-muted-foreground ${props.large ? "size-14" : "size-11"}`}
  >
    <Show
      when={props.picture}
      fallback={<Icon name={CATEGORY_ICONS[props.category]} size={props.large ? 24 : 20} />}
    >
      {(src) => <img src={src()} alt="" class="size-full object-cover" />}
    </Show>
  </span>
);
