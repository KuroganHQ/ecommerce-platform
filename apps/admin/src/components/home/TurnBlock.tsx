import { type JSX, Show } from "solid-js";

export function TurnBlock(props: {
  id: string;
  title: string;
  note?: string;
  waits: boolean;
  children: JSX.Element;
}) {
  return (
    <section
      aria-labelledby={props.id}
      class="min-w-0"
      classList={{
        "rounded-[1.125rem] bg-turn p-1.5": props.waits,
        "overflow-hidden rounded-lg border border-border bg-background": !props.waits,
      }}
    >
      <div
        class="flex flex-wrap items-baseline justify-between gap-x-4"
        classList={{
          "px-3.5 pt-2 pb-3 text-turn-foreground": props.waits,
          "px-4 pt-4 pb-1 text-heading sm:px-5": !props.waits,
        }}
      >
        <h2 id={props.id} class="text-base font-bold text-inherit">
          {props.title}
        </h2>
        <Show when={props.note}>
          <p class="figures text-sm font-semibold">{props.note}</p>
        </Show>
      </div>
      <div
        class="has-[>[role=alert]]:p-4"
        classList={{ "overflow-hidden rounded-lg bg-background": props.waits }}
      >
        {props.children}
      </div>
    </section>
  );
}
