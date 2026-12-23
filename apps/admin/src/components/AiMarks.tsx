import { Badge } from "@platform/ui";
import { For, Show } from "solid-js";
import { t } from "../i18n/index.ts";
import { type EntityType, useAiMarks } from "../lib/ai.ts";

type FieldKey =
  | "name"
  | "slug"
  | "short_description"
  | "description_html"
  | "seo_title"
  | "seo_description"
  | "title"
  | "excerpt"
  | "blocks"
  | "labels";

const FIELDS: readonly string[] = [
  "name",
  "slug",
  "short_description",
  "description_html",
  "seo_title",
  "seo_description",
  "title",
  "excerpt",
  "blocks",
  "labels",
];

export function fieldLabel(field: string, locale: string): string {
  const name = field.startsWith("alt_")
    ? t("editor.altText")
    : FIELDS.includes(field)
      ? t(`ai.field_${field as FieldKey}`)
      : field;
  return `${name} (${locale.toUpperCase()})`;
}

export function AiMarks(props: { entityType: EntityType; entityId: string }) {
  const marks = useAiMarks(
    () => props.entityType,
    () => props.entityId,
  );
  return (
    <Show when={marks.data?.items.length}>
      <div class="flex flex-col gap-1">
        <p class="text-sm text-muted-foreground">{t("ai.marks")}</p>
        <ul class="flex flex-wrap gap-1.5" aria-label={t("ai.marks")}>
          <For each={marks.data?.items}>
            {(m) => (
              <li>
                <Badge tone="info">
                  {t("ai.aiLabel")}: {fieldLabel(m.field, m.locale)}
                </Badge>
              </li>
            )}
          </For>
        </ul>
      </div>
    </Show>
  );
}
