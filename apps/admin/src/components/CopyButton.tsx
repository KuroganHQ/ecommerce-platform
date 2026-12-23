import { Button, showToast } from "@platform/ui";
import { t } from "../i18n/index.ts";

export function CopyButton(props: { text: string }) {
  const copy = async () => {
    const done = await navigator.clipboard.writeText(props.text).then(
      () => true,
      () => false,
    );
    showToast({
      title: done ? t("common.copied") : t("common.copyFailed"),
      tone: done ? "success" : "error",
      closeLabel: t("common.close"),
    });
  };
  return (
    <Button
      class="relative z-10"
      category="tertiary"
      size="small"
      iconOnly
      icon="copy"
      aria-label={t("common.copy", { name: props.text })}
      onClick={() => void copy()}
    />
  );
}
