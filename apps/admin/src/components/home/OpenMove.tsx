import { buttonClass } from "@platform/ui";
import { A } from "@solidjs/router";
import { Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import { isBusy, isOpen, movePath } from "../../lib/moving.ts";
import { useMoves } from "../move/shared.ts";
import { TurnBlock } from "./TurnBlock.tsx";

/** A move that is not finished, above everything else on Home. */
export function OpenMove() {
  const moves = useMoves();
  const open = () => (moves.isError ? undefined : moves.data?.items.find(isOpen));
  return (
    <Show when={open()}>
      {(m) => (
        <TurnBlock id="open-move" title={t("move.home.title")} waits={!isBusy(m())}>
          <div class="flex flex-wrap items-center gap-x-4 gap-y-3 px-4 py-4 sm:px-5">
            <p class="min-w-0 flex-1 basis-60 wrap-anywhere text-sm text-pretty">
              {t(
                `move.home.${m().status as "collecting" | "reading" | "ready" | "writing" | "failed"}`,
                { address: m().address },
              )}
            </p>
            <A
              href={movePath()}
              class={buttonClass({ variant: isBusy(m()) ? "default" : "confirm" }, "max-sm:w-full")}
            >
              {t(isBusy(m()) ? "move.home.look" : "move.home.open")}
            </A>
          </div>
        </TurnBlock>
      )}
    </Show>
  );
}
