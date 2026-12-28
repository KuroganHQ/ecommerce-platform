import { useSearchParams } from "@solidjs/router";
import { createEffect, createSignal, on, onCleanup } from "solid-js";

export function useSearchText() {
  const [params, setParams] = useSearchParams();
  const q = () => (typeof params.q === "string" ? params.q : "");
  const [text, setText] = createSignal(q());
  let synced = q();
  createEffect(
    on(
      text,
      (value) => {
        const timer = setTimeout(() => {
          synced = value.trim();
          setParams({ q: synced || undefined });
        }, 300);
        onCleanup(() => clearTimeout(timer));
      },
      { defer: true },
    ),
  );
  createEffect(() => {
    if (q() === synced) return;
    synced = q();
    setText(synced);
  });
  return { q, text, setText };
}

export function settledText(text: () => string) {
  const [settled, setSettled] = createSignal(text().trim());
  createEffect(
    on(
      text,
      (value) => {
        const timer = setTimeout(() => setSettled(value.trim()), 300);
        onCleanup(() => clearTimeout(timer));
      },
      { defer: true },
    ),
  );
  return settled;
}
