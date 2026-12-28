import type { OrderPayment } from "@platform/storefront-sdk/types";

const POLL_MS = 2000;
const MAX_POLLS = 90;
const POLLS_IN_AN_HOUR = 1800;
const EVERY_NTH_AT_BANK = 15;

const awaitsPayment = (p: OrderPayment) =>
  Boolean(p.change) || ["unpaid", "authorized", "failed"].includes(p.status);

const slowly = (p: OrderPayment) =>
  Boolean(p.at_bank) ||
  (["tatrapay", "besteron", "gopay"].includes(p.method) && p.attempt?.status === "pending");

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
      const most = slowly(seen) ? POLLS_IN_AN_HOUR : MAX_POLLS;
      if (!(awaitsPayment(seen) || lacksName(seen)) || ++polls > most) return stop();
      if (polls > MAX_POLLS && polls % EVERY_NTH_AT_BANK) return;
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
