import { Button } from "@platform/ui";
import { t } from "../i18n/index.ts";

export function ExportButton(props: {
  name: string;
  disabled: boolean;
  busy: boolean;
  onClick: () => void;
}) {
  return (
    <Button
      icon="export"
      aria-label={props.name}
      title={props.name}
      disabled={props.disabled}
      loading={props.busy}
      onClick={() => props.onClick()}
    >
      <span class="max-md:sr-only">{t("products.export")}</span>
    </Button>
  );
}
