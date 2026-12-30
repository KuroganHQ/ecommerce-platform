import { Button, Card, Icon, linkClass } from "@platform/ui";
import { Show } from "solid-js";
import { t } from "../../i18n/index.ts";
import { PreviewFrame } from "./Preview.tsx";

export function PreviewCard(props: {
  preview: { number: number; url: string };
  publish: (() => void) | undefined;
  onClose: () => void;
}) {
  const title = () => t("themes.previewOf", { number: props.preview.number });
  return (
    <Card
      id="theme-preview"
      class="scroll-mt-4"
      labelledBy="preview-h"
      title={title()}
      description={t("themes.previewHint")}
      actions={
        <>
          <a
            class={`inline-flex items-center gap-1 text-sm ${linkClass}`}
            href={props.preview.url}
            target="_blank"
            rel="noopener noreferrer"
          >
            {t("themes.openTab")}
            <Icon name="external-link" />
          </a>
          <Button size="small" onClick={() => props.onClose()}>
            {t("common.close")}
          </Button>
          <Show when={props.publish}>
            {(publish) => (
              <Button size="small" variant="confirm" onClick={() => publish()()}>
                {t("themes.publishVersion", { number: props.preview.number })}
              </Button>
            )}
          </Show>
        </>
      }
    >
      <PreviewFrame title={title()} url={props.preview.url} />
    </Card>
  );
}
