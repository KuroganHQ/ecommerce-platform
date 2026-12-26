import { Popover } from "@kobalte/core/popover";
import { Tabs as KTabs } from "@kobalte/core/tabs";
import { createUniqueId, For, type JSX, Show } from "solid-js";
import { Button } from "./button.tsx";
import { Checkbox, Radio } from "./field.tsx";
import { Icon } from "./icon.tsx";

export interface FilterField {
  id: string;
  label: string;
  /** What the filter is set to, in words, one for each chosen value; `undefined` while it is off. */
  value: string | readonly string[] | undefined;
  onClear: () => void;
  /** The controls that set it. */
  content: () => JSX.Element;
}

/**
 * The filters of a list: a chip for each one that is on, and a button that opens a panel with the
 * fields on the left and the options of the chosen field on the right. Pass the same `fields`
 * array on every render (with getters for what changes), or the open panel loses its focus.
 */
export function FilterBar(props: {
  /** Name of the panel and of the list of chips. */
  label: string;
  addLabel: string;
  doneLabel: string;
  removeLabel: (field: string) => string;
  fields: readonly FilterField[];
}) {
  let trigger!: HTMLButtonElement;
  const active = () => props.fields.filter((field) => field.value !== undefined);
  return (
    <div class="flex min-w-0 flex-wrap items-center gap-2">
      <Popover placement="bottom-start" gutter={4} overflowPadding={16} fitViewport>
        <Popover.Trigger as={Button} icon="filter" ref={trigger}>
          {props.addLabel}
        </Popover.Trigger>
        <Popover.Portal>
          <Popover.Content class="z-50 flex max-h-(--kb-popper-content-available-height) w-[30rem] max-w-[calc(100vw-2rem)] flex-col rounded-md border border-border-strong bg-card shadow-overlay outline-none">
            <Popover.Title class="sr-only">{props.label}</Popover.Title>
            <KTabs
              orientation="vertical"
              class="grid min-h-0 flex-1 grid-cols-[minmax(0,2fr)_minmax(0,3fr)] overflow-y-auto"
            >
              <KTabs.List
                aria-label={props.label}
                class="flex flex-col gap-0.5 border-r border-border p-1"
              >
                <For each={props.fields}>
                  {(field) => (
                    <KTabs.Trigger
                      value={field.id}
                      class="flex min-h-control items-center justify-between gap-1 rounded-sm px-2 py-1 text-left text-sm text-foreground
                        hover:bg-muted data-[selected]:bg-muted data-[selected]:font-semibold data-[selected]:text-heading"
                    >
                      {field.label}
                      <Show when={field.value !== undefined}>
                        <Icon name="check" size={12} />
                      </Show>
                    </KTabs.Trigger>
                  )}
                </For>
              </KTabs.List>
              <For each={props.fields}>
                {(field) => (
                  <KTabs.Content value={field.id} class="min-w-0 p-3">
                    {field.content()}
                  </KTabs.Content>
                )}
              </For>
            </KTabs>
            <div class="flex justify-end border-t border-border p-2">
              <Popover.CloseButton as={Button} size="small" aria-label={props.doneLabel}>
                {props.doneLabel}
              </Popover.CloseButton>
            </div>
          </Popover.Content>
        </Popover.Portal>
      </Popover>
      <Show when={active().length}>
        <ul aria-label={props.label} class="flex min-w-0 flex-wrap items-center gap-2">
          <For each={active()}>
            {(field) => (
              <li class="flex min-h-control max-w-full items-center gap-1 rounded-md border border-border-strong bg-subtle pr-1 pl-3 text-sm text-foreground">
                <span class="wrap-anywhere min-w-0">
                  {field.label}: <ChipValue value={field.value} />
                </span>
                <Button
                  iconOnly
                  size="small"
                  category="tertiary"
                  icon="close"
                  aria-label={props.removeLabel(field.label)}
                  onClick={() => {
                    field.onClear();
                    trigger.focus();
                  }}
                />
              </li>
            )}
          </For>
        </ul>
      </Show>
    </div>
  );
}

function ChipValue(props: { value: FilterField["value"] }) {
  const values = () => [props.value ?? []].flat();
  return (
    <Show when={values().length > 1} fallback={<span class="font-semibold">{values()[0]}</span>}>
      <span aria-hidden="true" class="font-semibold">
        {values()[0]} +{values().length - 1}
      </span>
      <span class="sr-only">{values().join(", ")}</span>
    </Show>
  );
}

type Choice<T extends string> =
  | { multiple?: false; value: T | undefined; onChange: (value: T) => void }
  | { multiple: true; value: readonly T[] | undefined; onChange: (values: T[]) => void };

/** The options of a `FilterField`: choose one, or any number of them with `multiple`. */
export function FilterOptions<T extends string>(
  props: { label: string; options: readonly { value: T; label: string }[] } & Choice<T>,
) {
  const name = createUniqueId();
  const chosen = (value: T) =>
    props.multiple ? !!props.value?.includes(value) : props.value === value;
  const choose = (value: T, checked: boolean) => {
    if (!props.multiple) return props.onChange(value);
    const values = props.options.map((option) => option.value);
    props.onChange(values.filter((v) => (v === value ? checked : chosen(v))));
  };
  return (
    <fieldset class="flex flex-col gap-2">
      <legend class="sr-only">{props.label}</legend>
      <For each={props.options}>
        {(option) => (
          <Show
            when={props.multiple}
            fallback={
              <Radio
                name={name}
                label={option.label}
                checked={chosen(option.value)}
                onChange={() => choose(option.value, true)}
              />
            }
          >
            <Checkbox
              label={option.label}
              checked={chosen(option.value)}
              onChange={(checked) => choose(option.value, checked)}
            />
          </Show>
        )}
      </For>
    </fieldset>
  );
}
