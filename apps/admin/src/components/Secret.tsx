import { Button, showToast, TextField } from "@platform/ui";
import { t } from "../i18n/index.ts";

export async function copyText(text: string) {
  const copied = await navigator.clipboard.writeText(text).then(
    () => true,
    () => false,
  );
  showToast({
    title: t(copied ? "developers.copied" : "developers.copyFailed"),
    tone: copied ? undefined : "error",
    closeLabel: t("common.close"),
  });
}

/** A value to take elsewhere: read only, with a button that copies it. */
export const CopyField = (props: { label: string; value: string; description?: string }) => (
  <div class="flex flex-col gap-1">
    <div class="flex items-end gap-2">
      <TextField
        class="min-w-0 flex-1"
        inputClass="font-mono"
        label={props.label}
        value={props.value}
        onChange={() => undefined}
        readOnly
      />
      <Button
        aria-label={`${t("developers.copy")}: ${props.label}`}
        onClick={() => void copyText(props.value)}
      >
        {t("developers.copy")}
      </Button>
    </div>
    <p class="text-xs text-muted-foreground">{props.description}</p>
  </div>
);
