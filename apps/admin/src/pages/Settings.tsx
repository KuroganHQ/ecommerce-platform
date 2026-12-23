import { Card, Icon, linkClass } from "@platform/ui";
import { A } from "@solidjs/router";
import { For } from "solid-js";
import { PageHeader } from "../components/Page.tsx";
import { t } from "../i18n/index.ts";
import { useMembership } from "../lib/me.ts";
import { visibleSections } from "../lib/nav.ts";

export default function Settings() {
  const { access } = useMembership();
  return (
    <>
      <PageHeader title={t("nav.settings")} />
      <div class="grid gap-4 sm:grid-cols-2 xl:grid-cols-3">
        <For each={visibleSections("settings", access())}>
          {(topic) => (
            <Card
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
                      <A href={page.href} class={`inline-block py-1 ${linkClass}`}>
                        {t(page.label)}
                      </A>
                    </li>
                  )}
                </For>
              </ul>
            </Card>
          )}
        </For>
      </div>
    </>
  );
}
