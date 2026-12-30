import { Alert, Badge, Icon, type IconName } from "@platform/ui";
import { For, Show } from "solid-js";
import { t } from "../i18n/index.ts";
import {
  type AppRevision,
  differences,
  eventRows,
  hostsOf,
  type Permission,
  permissions,
} from "../lib/apps.ts";

function Rows(props: { title: string; icon: IconName; rows: Permission[]; plain?: boolean }) {
  return (
    <Show when={props.rows.length > 0}>
      <div class="flex flex-col gap-2">
        <h3 class="text-sm font-semibold text-heading">{props.title}</h3>
        <ul class="flex flex-col gap-2.5">
          <For each={props.rows}>
            {(row) => (
              <li class="flex gap-2.5 text-sm">
                <Icon name={props.icon} class="mt-0.5 text-muted-foreground" />
                <div class="min-w-0">
                  <span class="flex flex-wrap items-center gap-x-2 gap-y-1">
                    {row.text}
                    <Show when={row.personal && !props.plain}>
                      <Badge tone="warning">{t("developers.personal")}</Badge>
                    </Show>
                    <Show when={row.isNew && !props.plain}>
                      <Badge tone="info">{t("apps.new")}</Badge>
                    </Show>
                  </span>
                  <Show when={!props.plain && row.note}>
                    <p class="text-xs text-muted-foreground">{row.note}</p>
                  </Show>
                </div>
              </li>
            )}
          </For>
        </ul>
      </div>
    </Show>
  );
}

export function AppAccess(props: { asks: AppRevision; agreed?: AppRevision }) {
  const access = () => permissions(props.asks.scopes, props.agreed?.scopes);
  const events = () => eventRows(props.asks.events, props.agreed?.events);
  const changed = () => props.agreed && differences(props.asks, props.agreed);
  const onlyMoved = () =>
    changed()?.gone.length === 0 &&
    ![...access().see, ...access().change, ...events()].some((row) => row.isNew);
  return (
    <div class="flex flex-col gap-5">
      <Show when={changed()?.address}>
        {(address) => (
          <Alert tone="info">
            {t(`apps.moved.${address()}`, { hosts: hostsOf(props.asks).join(", ") })}{" "}
            <Show when={onlyMoved()}>{t("apps.restSame")}</Show>
          </Alert>
        )}
      </Show>
      <Rows title={t("apps.canSee")} icon="eye" rows={access().see} />
      <Rows title={t("apps.canChange")} icon="pencil" rows={access().change} />
      <Rows title={t("apps.toldWhen")} icon="bullhorn" rows={events()} />
      <Rows title={t("apps.gone")} icon="minus" rows={changed()?.gone ?? []} plain />
      <div class="flex flex-col gap-1 border-t border-border pt-4 text-sm text-muted-foreground">
        <p>{t("apps.never")}</p>
        <p class="wrap-anywhere">{t("apps.runsAt", { hosts: hostsOf(props.asks).join(", ") })}</p>
      </div>
    </div>
  );
}
