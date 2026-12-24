import { Card, linkClass } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { createSignal, onCleanup, Show } from "solid-js";
import { formatDateTime, t } from "../../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "../../lib/api.ts";
import { tenantKey } from "../../lib/me.ts";
import { shopOfPreview } from "../../lib/themes.ts";

type Version = Schemas["RevisionSummary"];

/** A preview link lives for an hour. */
const LINK_FRESH_MS = 50 * 60_000;

export const previewLink = (id: string) =>
  unwrap(
    api.POST("/admin/v1/themes/revisions/{id}/preview", {
      params: { header: tenantHeader(), path: { id } },
    }),
  );

const PHONE = { width: 390, height: 844 };
const COMPUTER = { width: 1280, height: 1100 };

/** The home page scaled down to the box. The frame is taller, which leaves the cookie bar out. */
function ShopPicture(props: { url: string | undefined }) {
  const [width, setWidth] = createSignal(0);
  const screen = () => (width() < 520 ? PHONE : COMPUTER);
  return (
    <div
      ref={(el) => {
        const watch = new ResizeObserver(([entry]) => entry && setWidth(entry.contentRect.width));
        watch.observe(el);
        onCleanup(() => watch.disconnect());
      }}
      inert
      class="relative aspect-[6/5] overflow-hidden rounded-md bg-subtle after:absolute after:inset-0 after:rounded-md after:border after:border-border @2xl:aspect-[16/9]"
    >
      <Show when={width() && props.url}>
        <iframe
          title={t("themes.picture")}
          src={props.url}
          sandbox="allow-scripts allow-same-origin allow-forms"
          referrerpolicy="no-referrer"
          class="absolute top-0 left-0 max-w-none origin-top-left"
          style={{
            width: `${screen().width}px`,
            height: `${screen().height}px`,
            transform: `scale(${width() / screen().width})`,
          }}
        />
      </Show>
    </div>
  );
}

export function LiveShop(props: { version: Version; address: string | null | undefined }) {
  const view = createQuery(() => ({
    queryKey: tenantKey("theme-live-view", props.version.id),
    enabled: Boolean(props.version.artifact_id),
    queryFn: () => previewLink(props.version.id),
    staleTime: LINK_FRESH_MS,
    retry: false,
  }));
  const address = () => (view.data ? shopOfPreview(view.data.url) : props.address);
  return (
    <Card labelledBy="live-shop" title={t("themes.now")}>
      <div
        class="grid gap-4"
        classList={{ "@4xl:grid-cols-[minmax(0,1fr)_16rem] @4xl:gap-6": !view.isError }}
      >
        <Show when={!view.isError}>
          <ShopPicture url={view.data?.url} />
        </Show>
        <dl class="flex flex-col gap-3 text-sm [&_dd]:text-heading [&_dt]:text-muted-foreground">
          <div>
            <dt>{t("themes.address")}</dt>
            <dd class="break-words">
              <Show when={address()} fallback={t("themes.noAddress")}>
                {(url) => (
                  <a href={url()} target="_blank" rel="noopener noreferrer" class={linkClass}>
                    {new URL(url()).host}
                  </a>
                )}
              </Show>
            </dd>
          </div>
          <div>
            <dt>{t("themes.since")}</dt>
            <dd class="figures">
              {formatDateTime(props.version.published_at ?? props.version.created_at)}
            </dd>
          </div>
          <div>
            <dt>{t("themes.lastChange")}</dt>
            <dd>
              {t(`themes.changes.${props.version.change as "fork"}`)}
              <span class="block text-xs text-muted-foreground">
                {t("themes.version", { number: props.version.number })}
              </span>
            </dd>
          </div>
        </dl>
      </div>
    </Card>
  );
}
