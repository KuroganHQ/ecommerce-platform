import { Button, Dialog } from "@platform/ui";
import { For, Show } from "solid-js";
import { plural, t } from "../i18n/index.ts";
import { QueryState } from "./Page.tsx";
import { type Holdings, holdingsText } from "./VariantsEditor.tsx";

interface Removed {
  name: string;
  /** Undefined for a variant that was never saved. */
  holdings: Holdings | undefined;
  typed: string[];
  pictures: number;
  parameters: string[];
}

/** Names what goes with the variants before they leave the form; open while there are any. */
export function RemoveVariants(props: {
  variants: Removed[];
  waitFor: Parameters<typeof QueryState>[0]["query"][];
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const waiting = () => props.waitFor.find((q) => q.data === undefined);
  const count = () => props.variants.length;
  const more = (v: Removed) =>
    [
      v.typed.length > 0 && t("editor.dropTyped", { prices: v.typed.join(", ") }),
      v.parameters.length > 0 && t("editor.dropParameters", { names: v.parameters.join(", ") }),
      v.pictures > 0 && plural("editor.dropPictures", v.pictures),
    ].filter(Boolean);
  return (
    <Dialog
      open={count() > 0}
      onOpenChange={(open) => !open && props.onCancel()}
      title={plural("editor.dropTitle", count())}
      description={plural("editor.dropDesc", count())}
      size="sm"
      footer={
        <>
          <Button onClick={props.onCancel}>{t("common.cancel")}</Button>
          <Button variant="danger" disabled={waiting() !== undefined} onClick={props.onConfirm}>
            {plural("editor.drop", count())}
          </Button>
        </>
      }
    >
      <Show
        when={waiting()}
        fallback={
          <ul class="flex max-h-64 flex-col gap-2 overflow-y-auto text-sm">
            <For each={props.variants}>
              {(v) => (
                <li>
                  <span class="font-semibold text-heading">
                    {v.name}
                    <Show when={v.holdings}>{(h) => `: ${holdingsText(h())}`}</Show>
                  </span>
                  <For each={more(v)}>
                    {(line) => <span class="block text-muted-foreground">{line}</span>}
                  </For>
                </li>
              )}
            </For>
          </ul>
        }
      >
        {(query) => <QueryState query={query()}>{() => null}</QueryState>}
      </Show>
    </Dialog>
  );
}
