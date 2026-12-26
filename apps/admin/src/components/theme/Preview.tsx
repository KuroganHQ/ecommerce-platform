import { SegmentedControl } from "@platform/ui";
import {
  createEffect,
  createMemo,
  createSignal,
  on,
  onCleanup,
  onMount,
  Show,
  untrack,
} from "solid-js";
import { t } from "../../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../../lib/api.ts";
import type { Moved } from "../../lib/beside.ts";
import { tenantKey } from "../../lib/me.ts";
import { type PreviewPlace, type PreviewText, readPlace } from "../../lib/preview-place.ts";
import { isPagePath, type TokenGroups } from "../../lib/themes.ts";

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
export type Screen = keyof typeof SCREENS;

export const fittingScreen = (width: number): Screen => (width < 520 ? "phone" : "computer");

export function useWidth() {
  const [width, setWidth] = createSignal(0);
  const measure = (el: Element) => {
    const watch = new ResizeObserver(([entry]) =>
      setWidth((before) => entry?.contentRect.width || before),
    );
    watch.observe(el);
    onCleanup(() => watch.disconnect());
  };
  return { width, measure, screen: () => fittingScreen(width()) };
}

interface Shown {
  url: string | undefined;
  tokens?: TokenGroups;
  editing?: boolean;
  texts?: PreviewText[];
  marketLocale?: string;
  reload?: Partial<Moved>;
  onPlace?: (place: PreviewPlace, locale: string) => void;
  onPage?: (path: string) => void;
}

function useMessages(frame: () => HTMLIFrameElement | undefined, props: Shown) {
  const [page, setPage] = createSignal<string | undefined>(undefined, { equals: false });
  const sent = new Set<string>();
  const typed = () => {
    const place = (text: PreviewText) => `${text.locale}.${text.id}.${text.part}`;
    const texts = (props.texts ?? []).filter((text) => text.changed || sent.has(place(text)));
    for (const text of texts) sent.add(place(text));
    return texts.map(({ id, part, text, locale }) => ({ id, part, text, locale }));
  };
  const pageAsks = ({ origin, source, data }: MessageEvent) => {
    if (!props.url || source !== frame()?.contentWindow) return;
    if (origin !== new URL(props.url).origin) return;
    if (data?.type === "look-preview-ready") {
      sent.clear();
      setPage(origin);
      if (isPagePath(data.path)) props.onPage?.(data.path);
    }
    // A theme can send this without a click, so it counts only while the person is in the frame.
    if (data?.type !== "edit-place" || !props.editing || document.activeElement !== frame()) return;
    const place = readPlace(data.place);
    if (place) props.onPlace?.(place, String(data.locale ?? ""));
  };
  window.addEventListener("message", pageAsks);
  onCleanup(() => window.removeEventListener("message", pageAsks));
  const tell = (message: () => object | undefined) =>
    createEffect(() => {
      const to = page();
      const data = message();
      if (to && data) frame()?.contentWindow?.postMessage(data, to);
    });
  tell(() => props.tokens && { type: "look-preview", tokens: props.tokens });
  tell(() => (props.editing === undefined ? undefined : { type: "edit-mode", on: props.editing }));
  createEffect(
    on(
      createMemo(() => props.reload),
      (reload) => {
        const to = untrack(page);
        if (to) frame()?.contentWindow?.postMessage({ type: "edit-reload", ...reload }, to);
      },
      { defer: true },
    ),
  );
  tell(() => {
    const texts = page() ? typed() : [];
    return texts.length
      ? { type: "edit-text", texts, marketLocale: props.marketLocale }
      : undefined;
  });
}

export function ScreenSwitch(props: { value: Screen; onChange: (screen: Screen) => void }) {
  return (
    <SegmentedControl
      label={t("themes.previewWidth")}
      hideLabel
      value={props.value}
      options={[
        { value: "phone", label: t("themes.widths.phone") },
        { value: "computer", label: t("themes.widths.computer") },
      ]}
      onChange={(v) => props.onChange(v === "phone" ? "phone" : "computer")}
    />
  );
}

export function PreviewFrame(props: Shown & { title: string; screen?: Screen; class?: string }) {
  const { width, measure, screen: fitting } = useWidth();
  const [chosen, setChosen] = createSignal<Screen>();
  const screen = () => props.screen ?? chosen() ?? fitting();
  let frame: HTMLIFrameElement | undefined;
  useMessages(() => frame, props);
  const scale = () => Math.min(1, width() / SCREENS[screen()].width);
  return (
    <div class="flex min-h-0 flex-1 flex-col gap-3">
      <Show when={!props.screen}>
        <ScreenSwitch value={screen()} onChange={setChosen} />
      </Show>
      <div
        ref={measure}
        class={`relative overflow-hidden rounded-md border border-border bg-subtle ${props.class ?? "h-[42rem]"}`}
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
