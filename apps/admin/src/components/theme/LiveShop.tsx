import { Card, linkClass } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { type JSX, Show } from "solid-js";
import { formatDateTime, t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import { shopOfPreview } from "../../lib/themes.ts";
import { previewLinkQuery, SCREENS, useWidth } from "./Preview.tsx";

type Version = Schemas["RevisionSummary"];

/** The home page scaled down to the box. The frame is taller, which leaves the cookie bar out. */
function ShopPicture(props: { url: string | undefined }) {
  const { width, measure, screen: fitting } = useWidth();
  const screen = () => SCREENS[fitting()];
  return (
    <div
      ref={measure}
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

export function LiveShop(props: {
  version: Version;
  address: string | null | undefined;
  other?: JSX.Element;
  actions?: JSX.Element;
}) {
  const view = createQuery(() =>
    previewLinkQuery(props.version.artifact_id ? props.version.id : undefined),
  );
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
        <div class="flex flex-col gap-5">
          <div class="flex flex-wrap gap-2 empty:hidden @4xl:flex-col">{props.actions}</div>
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
            {props.other}
          </dl>
        </div>
      </div>
    </Card>
  );
}
