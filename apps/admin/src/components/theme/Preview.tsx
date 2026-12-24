import { SegmentedControl } from "@platform/ui";
import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../../lib/api.ts";
import { tenantKey } from "../../lib/me.ts";

const LINK_FRESH_MS = 50 * 60_000;

export const previewLink = (id: string) =>
  unwrap(
    api.POST("/admin/v1/themes/revisions/{id}/preview", {
      params: { header: tenantHeader(), path: { id } },
    }),
  );

export const previewLinkQuery = (id: string | undefined) => ({
  queryKey: tenantKey("theme-preview-link", id),
  enabled: Boolean(id),
  queryFn: async () => ({ id, url: (await previewLink(id ?? "")).url }),
  staleTime: LINK_FRESH_MS,
});

export const SCREENS = {
  phone: { width: 390, height: 844 },
  computer: { width: 1280, height: 1100 },
};
type Screen = keyof typeof SCREENS;

export function useWidth() {
  const [width, setWidth] = createSignal(0);
  const measure = (el: Element) => {
    const watch = new ResizeObserver(([entry]) => entry && setWidth(entry.contentRect.width));
    watch.observe(el);
    onCleanup(() => watch.disconnect());
  };
  return { width, measure, screen: (): Screen => (width() < 520 ? "phone" : "computer") };
}

export function PreviewFrame(props: { title: string; url: string | undefined }) {
  const { width, measure, screen: fitting } = useWidth();
  const [chosen, setChosen] = createSignal<Screen>();
  const screen = () => chosen() ?? fitting();
  let frame: HTMLIFrameElement | undefined;
  const scale = () => Math.min(1, width() / SCREENS[screen()].width);
  return (
    <div class="flex flex-col gap-3">
      <SegmentedControl
        label={t("themes.previewWidth")}
        hideLabel
        value={screen()}
        options={[
          { value: "phone", label: t("themes.widths.phone") },
          { value: "computer", label: t("themes.widths.computer") },
        ]}
        onChange={(v) => setChosen(v === "phone" ? "phone" : "computer")}
      />
      <div
        ref={measure}
        class="relative h-[42rem] overflow-hidden rounded-md border border-border bg-subtle"
      >
        <Show when={width() ? props.url : undefined} keyed>
          {(url) => {
            const focused = document.activeElement === frame;
            onMount(() => focused && frame?.focus());
            return (
              /* A21: the preview origin is sandboxed; it is never the admin's own origin. */
              <iframe
                ref={frame}
                title={props.title}
                src={url}
                sandbox="allow-scripts allow-same-origin allow-forms"
                referrerpolicy="no-referrer"
                class="absolute top-0 max-w-none origin-top-left bg-card"
                style={{
                  left: `${(width() - SCREENS[screen()].width * scale()) / 2}px`,
                  width: `${SCREENS[screen()].width}px`,
                  height: `${100 / scale()}%`,
                  transform: `scale(${scale()})`,
                }}
              />
            );
          }}
        </Show>
      </div>
    </div>
  );
}
