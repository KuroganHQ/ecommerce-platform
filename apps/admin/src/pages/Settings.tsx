import { Card, Icon } from "@platform/ui";
import { A } from "@solidjs/router";
import { For, Show } from "solid-js";
import { Jumps } from "../components/Jumps.tsx";
import { PageHeader } from "../components/Page.tsx";
import { t } from "../i18n/index.ts";
import { useMembership } from "../lib/me.ts";
import { accountSecurity, visibleSections } from "../lib/nav.ts";

const pageLink =
  "flex min-h-control-sm items-center justify-between gap-2 rounded-md px-2 py-1.5 font-medium text-heading hover:bg-muted";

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
              <ul class="-mx-2 flex flex-col text-sm">
                <For each={topic.pages}>
                  {(page) => (
                    <li>
                      <A
                        href={page.href}
                        aria-label={t(page.label)}
                        aria-describedby={page.hint && `${topic.id}-${page.label}`}
                        class={pageLink}
                      >
                        <span>
                          {t(page.label)}
                          <Show when={page.hint}>
                            {(hint) => (
                              <span
                                id={`${topic.id}-${page.label}`}
                                class="block text-xs font-normal text-muted-foreground"
                              >
                                {t(hint())}
                              </span>
                            )}
                          </Show>
                        </span>
                        <Icon name="chevron-right" size={16} class="text-faint-foreground" />
                      </A>
                    </li>
                  )}
                </For>
                <Show when={topic.id === "team"}>
                  <li>
                    <A href={accountSecurity.href} class={pageLink}>
                      {t(accountSecurity.label)}
                      <Icon name="chevron-right" size={16} class="text-faint-foreground" />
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
