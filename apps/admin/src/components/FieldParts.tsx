import { errorClass, hintClass, labelClass, Radio } from "@platform/ui";
import { createUniqueId, For, type JSX, Show } from "solid-js";

export function Group(props: {
  legend: string;
  field: string;
  hint?: string;
  error?: string;
  children: JSX.Element;
}) {
  const id = createUniqueId();
  return (
    <fieldset data-field={props.field} aria-describedby={id} class="flex min-w-0 flex-col gap-2">
      <legend class={`mb-2 ${labelClass}`}>{props.legend}</legend>
      {props.children}
      <div id={id} class="flex flex-col gap-1 empty:hidden">
        <Show when={props.hint}>
          <p class={hintClass}>{props.hint}</p>
        </Show>
        <Show when={props.error}>
          <p class={errorClass}>{props.error}</p>
        </Show>
      </div>
    </fieldset>
  );
}

export function Choice<T extends string>(props: {
  legend: string;
  field: string;
  value: string;
  options: readonly { value: T; label: string }[];
  onChange: (value: T) => void;
}) {
  const name = createUniqueId();
  return (
    <Group legend={props.legend} field={props.field}>
      <div class="flex flex-wrap gap-x-6 gap-y-2">
        <For each={props.options}>
          {(o) => (
            <Radio
              name={name}
              label={o.label}
              checked={props.value === o.value}
              onChange={() => props.onChange(o.value)}
            />
          )}
        </For>
      </div>
    </Group>
  );
}
