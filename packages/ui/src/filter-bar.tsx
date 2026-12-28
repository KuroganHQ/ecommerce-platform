import { Popover } from "@kobalte/core/popover";
import { Tabs as KTabs } from "@kobalte/core/tabs";
import { createSignal, For, type JSX, Show, untrack } from "solid-js";
import { Button } from "./button.tsx";
import { Checkbox } from "./field.tsx";
import { Icon } from "./icon.tsx";
import { Spinner } from "./states.tsx";

export interface FilterField {
  id: string;
  label: string;
  /** What the filter is set to, in words, one for each chosen value; `undefined` while it is off. */
  value: string | readonly string[] | undefined;
  onClear: () => void;
  /** The controls that set it. */
  content: () => JSX.Element;
}

export interface FilterBarSlots {
  /** The search field. */
  search?: JSX.Element;
  /** What can be done with the whole list, such as its export. */
  actions?: JSX.Element;
  /** How many rows there are. */
  summary?: JSX.Element;
  /** What can be done with the chosen filters, such as saving them. */
  aside?: JSX.Element;
  /** What to announce while new rows are on their way. */
  busy?: string | false;
}

/**
 * The two rows above a list. The first holds the search, the button that opens the filters and the
 * actions; the second the count and a chip for each filter that is on, and is there without any.
 * Whatever comes and goes sits in the second row, so choosing a filter moves nothing. Pass the same
 * `fields` array on every render (with getters for what changes), or the open panel loses its focus.
 */
export function FilterBar(
  props: {
    /** Name of the panel and of the list of chips. */
    label: string;
    addLabel: string;
    doneLabel: string;
    removeLabel: (field: string) => string;
    fields: readonly FilterField[];
    /** Ids of the fields that the chosen view of the list sets: they get no chip. */
    viewFields?: readonly string[];
  } & FilterBarSlots,
) {
  let trigger!: HTMLButtonElement;
  const [open, setOpen] = createSignal(false);
  const [shown, setShown] = createSignal(props.fields[0]?.id);
  const active = () =>
    props.fields.filter((f) => f.value !== undefined && !props.viewFields?.includes(f.id));
  return (
    <div class="mb-2 flex flex-col gap-2">
      <div class="flex items-center gap-2">
        <div class="min-w-0 flex-1">{props.search}</div>
        <Popover
          open={open()}
          onOpenChange={setOpen}
          placement="bottom-end"
          gutter={4}
          overflowPadding={16}
          fitViewport
        >
          <Popover.Trigger as={Button} icon="filter" title={props.addLabel} ref={trigger}>
            <span class="max-md:sr-only">{props.addLabel}</span>
          </Popover.Trigger>
          <Popover.Portal>
            <Popover.Content class="slide-in z-50 flex max-h-(--kb-popper-content-available-height) w-[30rem] max-w-[calc(100vw-2rem)] flex-col rounded-lg border border-border-strong bg-card shadow-overlay outline-none">
              <Popover.Title class="sr-only">{props.label}</Popover.Title>
              <KTabs
                orientation="vertical"
                value={shown()}
                onChange={setShown}
                class="grid min-h-[min(var(--panel),calc(var(--kb-popper-content-available-height)-4.5rem))] flex-1 grid-cols-[minmax(0,2fr)_minmax(0,3fr)] overflow-y-auto"
                style={{ "--panel": props.fields.length > 3 ? "21rem" : "11rem" }}
              >
                <KTabs.List
                  aria-label={props.label}
                  class="flex flex-col gap-0.5 border-r border-border p-1.5"
                >
                  <For each={props.fields}>
                    {(field) => (
                      <KTabs.Trigger
                        value={field.id}
                        class="flex min-h-control-sm items-center justify-between gap-1 rounded-sm px-2 py-1.5 text-left text-sm text-foreground
                          hover:bg-muted data-[selected]:bg-muted data-[selected]:font-semibold data-[selected]:text-heading"
                      >
                        {field.label}
                        <Show when={field.value !== undefined}>
                          <Icon name="check" size={14} class="text-accent-700" />
                        </Show>
                      </KTabs.Trigger>
                    )}
                  </For>
                </KTabs.List>
                <For each={props.fields}>
                  {(field) => (
                    <KTabs.Content value={field.id} class="min-w-0 p-4">
                      {untrack(field.content)}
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
        {props.actions}
      </div>
      <div class="flex min-h-control-sm items-start gap-2">
        <div class="flex min-w-0 flex-1 flex-wrap items-center gap-2">
          <div class="flex min-h-control-sm items-center gap-2 text-sm text-muted-foreground">
            {props.summary}
            <Show when={props.busy}>
              <Spinner size="sm" />
            </Show>
            <span aria-live="polite" class="sr-only">
              {props.busy}
            </span>
          </div>
          <Show when={active().length}>
            <ul aria-label={props.label} class="flex min-w-0 flex-wrap items-center gap-2">
              <For each={active()}>
                {(field) => (
                  <li class="flex min-h-control-sm max-w-full items-center rounded-md border border-border-strong bg-background text-xs text-foreground">
                    <button
                      type="button"
                      aria-haspopup="dialog"
                      class="wrap-anywhere min-h-[calc(var(--control-h-sm)-2px)] min-w-0 rounded-l-md pr-1 pl-2.5 text-left hover:text-accent-700"
                      onClick={() => {
                        setShown(field.id);
                        setOpen(true);
                      }}
                    >
                      {field.label}: <ChipValue value={field.value} />
                    </button>
                    <button
                      type="button"
                      aria-label={props.removeLabel(field.label)}
                      class="mr-0.5 grid size-6.5 shrink-0 place-items-center rounded-sm text-muted-foreground hover:bg-muted hover:text-foreground max-md:size-10"
                      onClick={() => {
                        field.onClear();
                        trigger.focus();
                      }}
                    >
                      <Icon name="close" size={14} />
                    </button>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        </div>
        {props.aside}
      </div>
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

/** The options of a `FilterField`: any number of them can be chosen. */
export function FilterOptions<T extends string>(props: {
  label: string;
  options: readonly { value: T; label: string }[];
  value: readonly T[] | undefined;
  onChange: (values: T[]) => void;
}) {
  const chosen = (value: T) => !!props.value?.includes(value);
  const choose = (value: T, checked: boolean) => {
    const values = props.options.map((option) => option.value);
    props.onChange(values.filter((v) => (v === value ? checked : chosen(v))));
  };
  return (
    <fieldset class="flex flex-col gap-2">
      <legend class="sr-only">{props.label}</legend>
      <For each={props.options}>
        {(option) => (
          <Checkbox
            label={option.label}
            checked={chosen(option.value)}
            onChange={(checked) => choose(option.value, checked)}
          />
        )}
      </For>
    </fieldset>
  );
}
