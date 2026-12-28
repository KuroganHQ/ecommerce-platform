import { Card, Icon, linkClass } from "@platform/ui";
import { A } from "@solidjs/router";
import { For, Show } from "solid-js";
import { Jumps } from "../components/Jumps.tsx";
import { PageHeader } from "../components/Page.tsx";
import { t } from "../i18n/index.ts";
import { useMembership } from "../lib/me.ts";
import { accountSecurity, visibleSections } from "../lib/nav.ts";

export default function Settings() {
  const { access } = useMembership();
  const topics = () => visibleSections("settings", access());
  return (
    <>
      <PageHeader title={t("nav.settings")} />
      <Jumps
        label={t("content.parts")}
        to={topics().map((topic) => ({
          headingId: `settings-${topic.id}`,
          label: t(topic.label),
        }))}
      />
      <div class="grid gap-4 sm:grid-cols-2 xl:grid-cols-3">
        <For each={topics()}>
          {(topic) => (
            <Card
              labelledBy={`settings-${topic.id}`}
              title={
                <span class="flex items-center gap-2">
                  <Icon name={topic.icon} class="text-muted-foreground" />
                  {t(topic.label)}
                </span>
              }
            >
              <p class="mb-2 text-sm text-muted-foreground">{t(topic.description)}</p>
              <ul class="flex flex-col items-start text-sm">
                <For each={topic.pages}>
                  {(page) => (
                    <li>
                      <A
                        href={page.href}
                        class={`inline-flex items-center py-1 max-md:min-h-control ${linkClass}`}
                      >
                        {t(page.label)}
                      </A>
                      <Show when={page.hint}>
                        {(hint) => <p class="pb-1 text-xs text-muted-foreground">{t(hint())}</p>}
                      </Show>
                    </li>
                  )}
                </For>
                <Show when={topic.id === "team"}>
                  <li>
                    <A
                      href={accountSecurity.href}
                      class={`inline-flex items-center py-1 max-md:min-h-control ${linkClass}`}
                    >
                      {t(accountSecurity.label)}
                    </A>
                  </li>
                </Show>
              </ul>
            </Card>
          )}
        </For>
      </div>
    </>
  );
}
