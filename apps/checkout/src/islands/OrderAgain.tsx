import { createSignal, Show } from "solid-js";
import { call } from "../lib/client";
import { Button, errorClass } from "../ui.tsx";
import HydratedControls from "./HydratedControls";

export default function OrderAgain(props: {
  id: string;
  label: string;
  error: string;
  closed: string;
}) {
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal<string>();
  const open = async () => {
    setBusy(true);
    setFailed(undefined);
    const res = await call<{ url: string }>(
      "POST",
      `/_p/account/orders/${props.id}/order-again`,
      {},
    );
    if (res.data) return window.location.assign(res.data.url);
    if (res.status === 401) return window.location.reload();
    setBusy(false);
    setFailed(res.code === "shop_closed" ? props.closed : props.error);
  };
  return (
    <HydratedControls class="grid justify-items-start gap-2">
      <Button variant="primary" loading={busy()} onClick={() => void open()}>
        {props.label}
      </Button>
      <Show when={failed()}>
        <p role="alert" class={errorClass}>
          {failed()}
        </p>
      </Show>
    </HydratedControls>
  );
}
