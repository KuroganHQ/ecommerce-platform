import { Button, ErrorState } from "@platform/ui";
import { useLocation } from "@solidjs/router";
import { createEffect, ErrorBoundary, type JSX, on } from "solid-js";
import { t } from "../i18n/index.ts";

function Failed(props: { error: unknown; onLeave: () => void }) {
  const location = useLocation();
  createEffect(() => console.error(props.error));
  createEffect(on(() => location.pathname, props.onLeave, { defer: true }));
  return (
    <ErrorState
      title={t("app.pageFailed")}
      description={t("app.pageFailedHint")}
      action={<Button onClick={() => window.location.reload()}>{t("app.reload")}</Button>}
    />
  );
}

export function PageBoundary(props: { children: JSX.Element }) {
  return (
    <ErrorBoundary fallback={(error, reset) => <Failed error={error} onLeave={reset} />}>
      {props.children}
    </ErrorBoundary>
  );
}
