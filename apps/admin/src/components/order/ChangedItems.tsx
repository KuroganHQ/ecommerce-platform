import { Collapse } from "@platform/ui";
import { For, Show } from "solid-js";
import { plural, t } from "../../i18n/index.ts";
import type { Piece } from "../../lib/orders.ts";

const SHOWN = 5;

export function ChangedItems(props: { added: readonly Piece[]; removed: readonly Piece[] }) {
  const count = () => props.added.length + props.removed.length;
  const list = () => (
    <ul class="wrap-anywhere">
      <For each={props.removed}>{(item) => <li>{`− ${item.quantity} × ${item.name}`}</li>}</For>
      <For each={props.added}>{(item) => <li>{`+ ${item.quantity} × ${item.name}`}</li>}</For>
    </ul>
  );
  return (
    <Show when={count() > SHOWN} fallback={<Show when={count()}>{list()}</Show>}>
      <Collapse summary={plural("orderItems.changed", count())}>{list()}</Collapse>
    </Show>
  );
}

export function BeforeAndAfter(props: { before: readonly Piece[]; after: readonly Piece[] }) {
  const list = (title: string, items: readonly Piece[]) => (
    <div>
      <p class="font-semibold text-heading">{title}</p>
      <ul aria-label={title} class="wrap-anywhere">
        <For each={items}>{(item) => <li>{`${item.quantity} × ${item.name}`}</li>}</For>
      </ul>
    </div>
  );
  return (
    <Show when={props.before.length && props.after.length}>
      <Collapse summary={t("orderItems.both")}>
        <div class="grid gap-2 @xl:grid-cols-2">
          {list(t("orderItems.was"), props.before)}
          {list(t("orderItems.now"), props.after)}
        </div>
      </Collapse>
    </Show>
  );
}
