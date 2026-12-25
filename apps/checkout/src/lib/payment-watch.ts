import type { OrderPayment } from "@platform/storefront-sdk/types";

const POLL_MS = 2000;
const MAX_POLLS = 90;

const awaitsPayment = (p: OrderPayment) =>
  Boolean(p.change) || ["unpaid", "authorized", "failed"].includes(p.status);

const asksForMore = (p: OrderPayment) => p.change && !p.checking_until && p.change.id;

export function watchPayment(o: {
  initial: OrderPayment;
  read: () => Promise<OrderPayment | null>;
  show: (payment: OrderPayment) => void;
  reload: () => void;
}) {
  let seen = o.initial;
  const lacksName = (p: OrderPayment) =>
    awaitsPayment(o.initial) && p.method === "stripe" && p.status === "paid" && !p.paid_with;
  let timer: ReturnType<typeof setInterval> | undefined;
  const stop = () => clearInterval(timer);
  const start = () => {
    stop();
    let polls = 0;
    timer = setInterval(async () => {
      if (!(awaitsPayment(seen) || lacksName(seen)) || ++polls > MAX_POLLS) return stop();
      const now = await o.read();
      if (!now) return;
      const same =
        now.attempt?.id === o.initial.attempt?.id &&
        now.change?.id === o.initial.change?.id &&
        asksForMore(now) === asksForMore(o.initial);
      if (same) {
        seen = now;
        return o.show(now);
      }
      stop();
      o.reload();
    }, POLL_MS);
  };
  return { start, stop };
}
