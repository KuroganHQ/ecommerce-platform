import { Dialog } from "@platform/ui";
import { onCleanup, onMount } from "solid-js";
import { locale, t } from "../../i18n/index.ts";
import type { Schemas } from "../../lib/api.ts";
import { type MapAnswer, mapUrl, pointMessage } from "../../lib/packeta-map.ts";

export function PickupMap(props: {
  widget: Schemas["PacketaWidget"];
  country: string;
  onClose: (answer: MapAnswer) => void;
}) {
  const url = mapUrl(props.widget, props.country, locale());
  let frame: HTMLIFrameElement | undefined;
  const listen = (event: MessageEvent) => {
    const answer = pointMessage(event, frame?.contentWindow, url);
    if (answer) props.onClose(answer);
  };
  onMount(() => window.addEventListener("message", listen));
  onCleanup(() => window.removeEventListener("message", listen));
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && props.onClose({ point: null })}
      title={t("newOrder.map")}
      closeLabel={t("common.close")}
    >
      <iframe
        ref={frame}
        src={url.href}
        title={t("newOrder.map")}
        class="h-[65dvh] w-full rounded-md border border-border"
      />
      <p class="mt-3 text-sm text-muted-foreground">{t("newOrder.mapHelp")}</p>
    </Dialog>
  );
}
