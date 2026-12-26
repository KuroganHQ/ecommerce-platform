import { Button, ErrorState } from "@platform/ui";
import { type Component, lazy } from "solid-js";
import { t } from "../i18n/index.ts";

function PageFailed() {
  return (
    <ErrorState
      title={t("app.pageFailed")}
      description={t("app.pageFailedHint")}
      action={<Button onClick={() => window.location.reload()}>{t("app.reload")}</Button>}
    />
  );
}

export const lazyPage = <P extends object>(load: () => Promise<{ default: Component<P> }>) =>
  lazy(
    (): Promise<{ default: Component<P> }> =>
      load().catch((error: unknown) => {
        console.error(error);
        return { default: PageFailed };
      }),
  );
