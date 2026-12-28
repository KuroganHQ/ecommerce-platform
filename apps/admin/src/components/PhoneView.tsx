import { Alert, Button, Dialog } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { createSignal, Show } from "solid-js";
import { t } from "../i18n/index.ts";
import { api, tenantHeader, unwrap } from "../lib/api.ts";
import { refusal } from "../lib/content-api.ts";
import { tenantKey } from "../lib/me.ts";
import { PreviewFrame } from "./theme/Preview.tsx";

/** A published page (`/pages/…`) as a phone shows it, in the language of its address. */
export function PhoneView(props: { path: string; locale: string; title: string }) {
  const [open, setOpen] = createSignal(false);
  const link = createQuery(() => ({
    queryKey: tenantKey("phone-view", props.path, props.locale),
    enabled: open(),
    gcTime: 0,
    queryFn: async () => {
      const { url } = await unwrap(
        api.POST("/admin/v1/home/preview", {
          params: { header: tenantHeader() },
          body: { live: true, locale: props.locale },
        }),
      );
      const page = new URL(url);
      page.pathname = page.pathname.replace(/\/$/, "") + props.path;
      return page.href;
    },
  }));
  return (
    <>
      <Button onClick={() => setOpen(true)}>{t("content.phoneView")}</Button>
      <Dialog
        open={open()}
        onOpenChange={setOpen}
        size="sm"
        title={t("content.phoneView")}
        closeLabel={t("common.close")}
      >
        <Show when={link.error}>{(e) => <Alert tone="info">{refusal(e())}</Alert>}</Show>
        <PreviewFrame title={props.title} url={link.data} screen="phone" class="h-[70dvh]" />
      </Dialog>
    </>
  );
}
