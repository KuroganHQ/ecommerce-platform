import { Badge, buttonClass, Card, EmptyState } from "@platform/ui";
import { A } from "@solidjs/router";
import { For, Show } from "solid-js";
import { t } from "../i18n/index.ts";
import { developerState, useMyApps } from "../lib/apps.ts";
import { mediaUrl } from "../lib/config.ts";
import { AppIcon } from "./AppIcon.tsx";
import { QueryState } from "./Page.tsx";

const Register = () => (
  <A href="/settings/developers/apps/new" class={buttonClass({})}>
    {t("myApps.register")}
  </A>
);

export function MyApps() {
  const apps = useMyApps(() => true);
  return (
    <Card
      padding="none"
      labelledBy="my-apps"
      title={t("myApps.title")}
      description={t("myApps.lead")}
      actions={
        <Show when={apps.data?.items.length}>
          <Register />
        </Show>
      }
    >
      <QueryState query={apps}>
        {(data) => (
          <Show
            when={data.items.length > 0}
            fallback={
              <EmptyState
                icon="apps"
                title={t("myApps.emptyTitle")}
                description={t("myApps.emptyDesc")}
                action={<Register />}
              />
            }
          >
            <ul class="divide-y divide-border" aria-labelledby="my-apps">
              <For each={data.items}>
                {(app) => (
                  <li class="relative flex items-center gap-3 px-4 py-3 hover:bg-subtle sm:px-5">
                    <AppIcon
                      category={app.latest.category}
                      picture={app.latest.icon_key ? mediaUrl(app.latest.icon_key) : undefined}
                    />
                    <div class="flex min-w-0 flex-1 flex-wrap items-center justify-between gap-x-3 gap-y-1">
                      <A
                        href={`/settings/developers/apps/${app.id}`}
                        class="font-semibold wrap-anywhere text-heading after:absolute after:inset-0 hover:underline"
                      >
                        {app.latest.name}
                      </A>
                      <Badge tone={developerState(app).tone}>{developerState(app).label}</Badge>
                    </div>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        )}
      </QueryState>
    </Card>
  );
}
