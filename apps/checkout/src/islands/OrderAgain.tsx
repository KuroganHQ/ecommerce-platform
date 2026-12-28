import { createSignal, Show } from "solid-js";
import { call } from "../lib/client";
import { Button, errorClass } from "../ui.tsx";
import HydratedControls from "./HydratedControls";

export default function OrderAgain(props: { id: string; label: string; error: string }) {
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal(false);
  const open = async () => {
    setBusy(true);
    setFailed(false);
    const res = await call<{ url: string }>(
      "POST",
      `/_p/account/orders/${props.id}/order-again`,
      {},
    );
    if (res.data) return window.location.assign(res.data.url);
    if (res.status === 401) return window.location.reload();
    setBusy(false);
    setFailed(true);
  };
  return (
    <HydratedControls class="grid justify-items-start gap-2">
      <Button variant="primary" loading={busy()} onClick={() => void open()}>
        {props.label}
      </Button>
      <Show when={failed()}>
        <p role="alert" class={errorClass}>
          {props.error}
        </p>
      </Show>
    </HydratedControls>
  );
}
