import { Checkbox } from "@platform/ui";
import { For } from "solid-js";
import { groupEvents } from "../lib/analytics.ts";
import { eventName, groupLabel } from "../lib/events.ts";

export function EventFields(props: {
  types: readonly string[];
  chosen: readonly string[];
  onChange: (events: string[]) => void;
}) {
  const toggle = (event: string, on: boolean) =>
    props.onChange(on ? [...props.chosen, event] : props.chosen.filter((e) => e !== event));
  return (
    <div class="grid gap-4 sm:grid-cols-2">
      <For each={groupEvents(props.types)}>
        {(g) => (
          <fieldset class="flex flex-col gap-1.5">
            <legend class="mb-1 text-sm font-semibold text-heading">{groupLabel(g.group)}</legend>
            <For each={g.events}>
              {(e) => (
                <Checkbox
                  label={eventName(e)}
                  description={e}
                  checked={props.chosen.includes(e)}
                  onChange={(on) => toggle(e, on)}
                />
              )}
            </For>
          </fieldset>
        )}
      </For>
    </div>
  );
}
