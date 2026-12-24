import type { OrderPayment } from "@platform/storefront-sdk/types";

const POLL_MS = 2000;
const MAX_POLLS = 90;

export function watchPayment(o: {
  attempt: string | undefined;
  waiting: () => boolean;
  read: () => Promise<OrderPayment | null>;
  show: (payment: OrderPayment) => void;
  reload: () => void;
}) {
  let timer: ReturnType<typeof setInterval> | undefined;
  const stop = () => clearInterval(timer);
  const start = () => {
    stop();
    let polls = 0;
    timer = setInterval(async () => {
      if (!o.waiting() || ++polls > MAX_POLLS) return stop();
      const now = await o.read();
      if (!now) return;
      if (now.attempt?.id === o.attempt) return o.show(now);
      stop();
      o.reload();
    }, POLL_MS);
  };
  return { start, stop };
}
