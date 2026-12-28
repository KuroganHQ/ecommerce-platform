import { t } from "@platform/storefront-sdk/format";
import { createSignal, Show } from "solid-js";
import { call } from "../lib/client";
import { Button } from "../ui.tsx";
import HydratedControls from "./HydratedControls";
import { problemText } from "./SignIn";

export default function GoogleConnection(props: { m: Record<string, string> }) {
  const m = props.m;
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const [removed, setRemoved] = createSignal(false);
  let outcome: HTMLParagraphElement | undefined;

  async function remove() {
    setBusy(true);
    setError("");
    const r = await call("DELETE", "/_p/account/google");
    setBusy(false);
    if (!r.ok) return setError(problemText(m, r.code));
    setRemoved(true);
    outcome?.focus();
  }

  return (
    <HydratedControls class="grid gap-3">
      <Show
        when={!removed()}
        fallback={
          <p ref={outcome} tabindex="-1" class="rounded-md bg-identity-wash p-3 text-sm">
            {t(m, "account.google_removed")}
          </p>
        }
      >
        <p class="text-sm">{t(m, "account.google_connected")}</p>
        <p id="google-remove-hint" class="text-sm text-muted-foreground">
          {t(m, "account.google_remove_hint")}
        </p>
        <Button
          variant="secondary"
          aria-describedby="google-remove-hint"
          loading={busy()}
          onClick={remove}
        >
          {t(m, "account.google_remove")}
        </Button>
      </Show>
      <div aria-live="polite">
        <Show when={error()}>
          <p role="alert" class="text-sm text-sale">
            {error()}
          </p>
        </Show>
      </div>
    </HydratedControls>
  );
}
