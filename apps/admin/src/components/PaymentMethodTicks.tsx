import { Checkbox, errorClass, hintClass, labelClass } from "@platform/ui";
import { createUniqueId, For } from "solid-js";
import { t } from "../i18n/index.ts";
import { BESTERON_METHODS, ticked, withTick } from "../lib/besteron.ts";

export function PaymentMethodTicks(props: {
  ref: (first: HTMLInputElement) => void;
  label: string;
  description: string;
  error: string | undefined;
  disabled: boolean;
  value: string;
  onChange: (value: string) => void;
}) {
  const id = createUniqueId();
  return (
    <fieldset
      ref={(el) => queueMicrotask(() => props.ref(el.querySelector("input") as HTMLInputElement))}
      class="flex min-w-0 flex-col gap-3"
      aria-describedby={id}
    >
      <legend class={`mb-1 ${labelClass}`}>{props.label}</legend>
      <p id={id} class={props.error ? errorClass : hintClass}>
        {props.error ?? props.description}
      </p>
      <For each={Object.entries(BESTERON_METHODS)}>
        {([currencies, methods]) => (
          <div class="flex flex-col gap-2">
            <p class={labelClass}>{currencies}</p>
            <div class="grid gap-2 sm:grid-cols-2">
              <For each={Object.entries(methods)}>
                {([code, name]) => (
                  <Checkbox
                    label={name ?? t("modules.besteron_card")}
                    disabled={props.disabled}
                    checked={ticked(props.value).includes(code)}
                    onChange={(on) => props.onChange(withTick(props.value, code, on))}
                  />
                )}
              </For>
            </div>
          </div>
        )}
      </For>
    </fieldset>
  );
}
