import { Badge, Icon, type IconName } from "@platform/ui";
import { For, Show } from "solid-js";
import { t } from "../i18n/index.ts";
import { type AppRevision, hostsOf, type Permission, permissions } from "../lib/apps.ts";
import { eventName } from "../lib/events.ts";

function Rows(props: { title: string; icon: IconName; rows: Permission[] }) {
  return (
    <Show when={props.rows.length > 0}>
      <div class="flex flex-col gap-2">
        <h3 class="text-sm font-semibold text-heading">{props.title}</h3>
        <ul class="flex flex-col gap-2.5">
          <For each={props.rows}>
            {(row) => (
              <li class="flex gap-2.5 text-sm">
                <Icon name={props.icon} class="mt-0.5 text-muted-foreground" />
                <span class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
                  {row.text}
                  <Show when={row.personal}>
                    <Badge tone="warning">{t("developers.personal")}</Badge>
                  </Show>
                  <Show when={row.isNew}>
                    <Badge tone="info">{t("apps.new")}</Badge>
                  </Show>
                </span>
              </li>
            )}
          </For>
        </ul>
      </div>
    </Show>
  );
}

/** What an app may see and do, in the words of a shop owner. `agreed` marks what is new. */
export function AppAccess(props: { asks: AppRevision; agreed?: AppRevision }) {
  const access = () => permissions(props.asks.scopes, props.agreed?.scopes);
  const events = () =>
    props.asks.events.map((e) => ({
      text: eventName(e),
      personal: false,
      isNew: props.agreed !== undefined && !props.agreed.events.includes(e),
    }));
  const moved = () =>
    props.agreed !== undefined && hostsOf(props.asks).join() !== hostsOf(props.agreed).join();
  return (
    <div class="flex flex-col gap-5">
      <Rows title={t("apps.canSee")} icon="eye" rows={access().see} />
      <Rows title={t("apps.canChange")} icon="pencil" rows={access().change} />
      <Rows title={t("apps.toldWhen")} icon="bullhorn" rows={events()} />
      <div class="flex flex-col gap-1 border-t border-border pt-4 text-sm text-muted-foreground">
        <p>{t("apps.never")}</p>
        <p class="wrap-anywhere">
          {t("apps.runsAt", { hosts: hostsOf(props.asks).join(", ") })}{" "}
          <Show when={moved()}>
            <Badge tone="info">{t("apps.new")}</Badge>
          </Show>
        </p>
      </div>
    </div>
  );
}
