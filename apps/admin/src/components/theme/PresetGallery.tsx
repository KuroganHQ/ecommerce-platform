import { Badge, Button, Card } from "@platform/ui";
import { For, Show } from "solid-js";
import { contentLocales, t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import { headingOf } from "../home/names.ts";
import { valueName } from "./LookFields.tsx";

export function PresetGallery(props: {
  gallery: Schemas["PresetGallery"];
  canTry: boolean;
  asked: string | undefined;
  onTry: (key: string) => void;
  onBack: (() => void) | undefined;
}) {
  return (
    <Card
      labelledBy="presets-h"
      title={t("themes.presets.title")}
      description={t("themes.presets.lead")}
      actions={
        <Show when={props.onBack}>
          {(back) => <Button onClick={() => back()()}>{t("themes.presets.back")}</Button>}
        </Show>
      }
    >
      <ul class="grid gap-x-4 gap-y-6 @lg:grid-cols-2 @4xl:grid-cols-3">
        <For each={props.gallery.items}>
          {(preset) => {
            const name = () => headingOf(preset.name, contentLocales());
            return (
              <li class="flex flex-col gap-3">
                <img
                  src={preset.picture}
                  alt=""
                  width="640"
                  height="480"
                  loading="lazy"
                  class="aspect-[4/3] w-full rounded-md border border-border object-cover object-top"
                />
                <div class="flex flex-1 flex-col gap-1">
                  <h3 class="flex flex-wrap items-center gap-2 font-semibold text-heading">
                    {name()}
                    <Show when={preset.key === props.gallery.current}>
                      <Badge tone="success">{t("themes.presets.current")}</Badge>
                    </Show>
                  </h3>
                  <p class="text-sm text-muted-foreground">
                    {headingOf(preset.audience, contentLocales())}
                  </p>
                </div>
                <Show when={props.canTry && preset.key !== props.gallery.current}>
                  <Button
                    class="self-start"
                    aria-label={t("themes.presets.tryNamed", { name: name() })}
                    loading={props.asked === preset.key}
                    disabled={props.asked !== undefined}
                    onClick={() => props.onTry(preset.key)}
                  >
                    {t("themes.presets.try")}
                  </Button>
                </Show>
              </li>
            );
          }}
        </For>
      </ul>
    </Card>
  );
}

export function leftOut(version: { data?: Schemas["RevisionDetail"] }): string {
  const { edits = [], look = [] } = version.data?.left_out ?? {};
  return [
    edits.length > 0 &&
      t("themes.presets.leftEdits", {
        edits: edits.map((text) => t("themes.presets.quoted", { text })).join(", "),
      }),
    look.length > 0 && t("themes.presets.leftLook", { values: look.map(valueName).join(", ") }),
  ]
    .filter(Boolean)
    .join(" ");
}
