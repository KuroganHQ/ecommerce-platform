import { imageAttrs, type Messages, t } from "@platform/storefront-sdk/format";
import type { Image } from "@platform/storefront-sdk/types";
import { createEffect, createMemo, createSignal, For, on, onMount, Show } from "solid-js";
import { imageIndex } from "../../lib/product-store";

/** Only the first photo is in the server HTML: Chrome loads lazy ones in a scroller at once. */
export default function PhotoWall(props: {
  images: Image[];
  sizes: { wide: string; half: string };
  name: string;
  labels: Messages;
}) {
  const [loaded, setLoaded] = createSignal(false);
  const [current, setCurrent] = createSignal(0);
  const [slot, setSlot] = createSignal(0);
  let strip: HTMLElement | undefined;
  onMount(() => {
    const reveal = () => setTimeout(() => setLoaded(true), 200);
    if (document.readyState === "complete") reveal();
    else addEventListener("load", reveal, { once: true });
  });
  const slotInView = () => {
    const heights = [...(strip?.children ?? [])].map((photo) => {
      const { top, bottom } = photo.getBoundingClientRect();
      return Math.min(bottom, innerHeight) - Math.max(top, 0);
    });
    return Math.max(0, heights.indexOf(Math.max(0, ...heights)));
  };
  const choose = () => {
    strip?.scrollTo({ left: 0 });
    setSlot(slotInView());
  };
  createEffect(on(imageIndex, choose, { defer: true }));
  const photos = createMemo(() => {
    const all = [...props.images];
    const chosen = imageIndex() ?? 0;
    const [shown, moved] = [all[chosen], all[slot()]];
    if (shown && moved) [all[slot()], all[chosen]] = [shown, moved];
    return loaded() ? all : all.slice(0, 1);
  });
  const wide = (i: number) => i === 0 && props.images.length % 2 === 1;

  return (
    <div class="relative -mx-4 md:mx-0">
      <section
        ref={strip}
        onScroll={(e) =>
          setCurrent(Math.round(e.currentTarget.scrollLeft / e.currentTarget.clientWidth))
        }
        onPointerDown={() => setLoaded(true)}
        class="flex snap-x snap-mandatory overflow-x-auto overscroll-x-contain [scrollbar-width:none] md:grid md:grid-cols-2 md:gap-2 md:overflow-visible"
        aria-label={t(props.labels, "product.gallery")}
        tabindex="0"
      >
        <For
          each={photos()}
          fallback={
            <p
              aria-hidden="true"
              class="grid aspect-[3/4] w-full place-items-center bg-muted font-display text-4xl text-subtle md:col-span-2"
            >
              {props.name}
            </p>
          }
        >
          {(img, i) => (
            <img
              {...imageAttrs(img, {
                sizes: wide(i()) ? props.sizes.wide : props.sizes.half,
                priority: i() === 0,
                width: 720,
              })}
              alt={img.alt}
              class="aspect-[3/4] w-full shrink-0 snap-start bg-muted object-cover"
              classList={{ "md:col-span-2": wide(i()) }}
            />
          )}
        </For>
      </section>
      <Show when={props.images.length > 1}>
        <p
          aria-hidden="true"
          class="absolute right-4 bottom-4 bg-card/90 px-2.5 py-1 text-xs font-semibold [font-variant-numeric:tabular-nums] md:hidden"
        >
          {current() + 1} / {props.images.length}
        </p>
      </Show>
    </div>
  );
}
