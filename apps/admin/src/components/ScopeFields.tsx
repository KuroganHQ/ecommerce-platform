import { Badge, FieldGroup, SelectField } from "@platform/ui";
import { For, Show } from "solid-js";
import { t } from "../i18n/index.ts";
import { type Access, SCOPE_AREAS, type ScopeArea } from "../lib/api-keys.ts";

export function ScopeFields(props: { access: Access; onChange: (access: Access) => void }) {
  const choose = (area: ScopeArea, level: string) => {
    const { [area]: _, ...others } = props.access;
    props.onChange(level === "read" || level === "write" ? { ...others, [area]: level } : others);
  };
  return (
    <FieldGroup legend={t("developers.access")} description={t("developers.accessHint")}>
      <ul class="divide-y divide-border">
        <For each={SCOPE_AREAS}>
          {({ area, levels, personal }) => (
            <li class="flex flex-col gap-2 py-3 first:pt-0 last:pb-0 sm:flex-row sm:items-center sm:justify-between sm:gap-6">
              <div class="min-w-0">
                <p class="flex flex-wrap items-center gap-2 text-sm font-semibold text-heading">
                  {t(`developers.areas.${area}.name`)}
                  <Show when={personal}>
                    <Badge tone="warning">{t("developers.personal")}</Badge>
                  </Show>
                </p>
                <p class="text-xs text-muted-foreground">{t(`developers.areas.${area}.desc`)}</p>
              </div>
              <SelectField
                class="shrink-0 sm:w-52"
                hideLabel
                label={t(`developers.areas.${area}.name`)}
                value={props.access[area] ?? "none"}
                options={(["none", ...levels] as const).map((level) => ({
                  value: level,
                  label: t(`developers.levels.${level}`),
                }))}
                onChange={(level) => choose(area, level)}
              />
            </li>
          )}
        </For>
      </ul>
    </FieldGroup>
  );
}
