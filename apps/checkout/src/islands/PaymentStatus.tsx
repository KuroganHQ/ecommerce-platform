import { t } from "@platform/storefront-sdk/format";
import type { NextAction, OrderPayment, PaymentStart } from "@platform/storefront-sdk/types";
import { createSignal, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import { call } from "../lib/client";
import { paymentNote } from "../lib/payment-note";
import { afterNewAttempt, leaveToPay } from "../lib/payment-return";
import { watchPayment } from "../lib/payment-watch";
import { loadStripe, type StripeElements, type StripeJs } from "../lib/stripe";
import { Button } from "../ui.tsx";

import HydratedControls from "./HydratedControls";
import { setLivePayment } from "./PaymentMethod";

type M = Record<string, string>;

/**
 * The order page's payment box (A10): polls the status while an attempt is open, offers to
 * continue to the provider or to pay again after a failure (a new attempt on the same order).
 * Stripe (WP11) is paid here: the Payment Element (Stripe.js is loaded only now, and only on
 * this page), or, locally without a real key, the clearly labelled test simulator.
 */
export default function PaymentStatus(props: { m: M; order: string; initial: OrderPayment }) {
  const m = props.m;
  const [p, setP] = createSignal(props.initial);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const [action, setAction] = createSignal<NextAction | null>(null);
  const [confirming, setConfirming] = createSignal(false);
  const base = `/_p/orders/${props.order}`;
  const open = () =>
    !p().checking_until &&
    p().attempt?.status === "pending" &&
    (Boolean(p().change) || p().status === "unpaid" || p().status === "authorized");

  const loadAgain = () => location.assign(afterNewAttempt(location.href));
  const watch = watchPayment({
    initial: props.initial,
    read: async () => {
      const r = await call<OrderPayment>("GET", `${base}/payment`);
      return r.ok ? r.data : null;
    },
    show: (now) => {
      setP(now);
      setLivePayment(now);
    },
    reload: loadAgain,
  });
  const againFrom = () => p().at_bank?.again_from;
  const [timeZoneKnown, setTimeZoneKnown] = createSignal(false);
  onMount(() => setTimeZoneKnown(true));
  onMount(async () => {
    if (p().method === "cod" || p().method === "bank_transfer") return;
    watch.start();
    const attempt = p().attempt;
    if (!p().can_pay || !open() || !attempt) return;
    if (agreedAtPayPal(p().method, location.search))
      await call("POST", `${base}/payment-attempts/${attempt.id}/init`, {});
    if (p().method !== "stripe") return;
    // Idempotent (A10): the same intent comes back; its client secret mounts the element.
    const r = await call<PaymentStart>("POST", `${base}/payment-attempts/${attempt.id}/init`, {});
    if (r.ok && r.data?.action?.type === "none") setConfirming(true);
    else if (r.ok && r.data?.action) setAction(r.data.action);
    else if (r.code !== "attempt_not_pending") setError(t(m, "order.payment_not_loaded"));
  });
  onCleanup(watch.stop);

  function failed(message: string) {
    setError(message);
    watch.start();
  }

  async function go(path: string) {
    setBusy(true);
    setError("");
    watch.stop();
    const r = await call<PaymentStart>("POST", path, {});
    const next = r.data?.action;
    if (r.ok && next?.type === "redirect") return leaveToPay(next.url, location.href);
    setBusy(false);
    if (r.ok || r.code === "payment_at_bank") return loadAgain();
    failed(t(m, "checkout.error"));
  }

  async function simulate(outcome: "succeeded" | "failed") {
    const attempt = p().attempt;
    if (!attempt) return;
    setBusy(true);
    setError("");
    const r = await call<OrderPayment>("POST", `${base}/payment-attempts/${attempt.id}/simulate`, {
      outcome,
    });
    setBusy(false);
    if (!r.ok || !r.data) return setError(t(m, "checkout.error"));
    setP(r.data);
    setAction(null);
    watch.start();
  }

  const message = () => {
    const note = confirming() && open() ? "order.payment_confirming" : paymentNote(p());
    const from = againFrom();
    if (from && !timeZoneKnown()) return null;
    const at = { hour: "2-digit", minute: "2-digit" } as const;
    const time = from ? new Date(from).toLocaleTimeString(document.documentElement.lang, at) : "";
    return note && t(m, note, { time });
  };

  return (
    <HydratedControls class="grid gap-3">
      <p class="text-sm">
        <span class="font-semibold">{t(m, "order.payment")}:</span>{" "}
        <span data-testid="payment-status">{t(m, `order.payment_status.${p().status}`)}</span>
      </p>
      <p role="status" aria-live="polite" class="text-sm">
        {message()}
      </p>
      <Show when={open() && action()}>
        {(a) => (
          <Switch>
            <Match when={a().type === "stripe_simulator"}>
              <section
                aria-labelledby="stripe-simulator"
                class="grid gap-2 rounded-md border-2 border-dashed border-muted-foreground bg-muted p-3"
              >
                <h3 id="stripe-simulator" class="font-display font-bold">
                  {t(m, "order.stripe_sim_title")}
                </h3>
                <p class="text-sm text-muted-foreground">{t(m, "order.stripe_sim_note")}</p>
                <div class="flex flex-wrap gap-2">
                  <Button
                    variant="primary"
                    loading={busy()}
                    onClick={() => void simulate("succeeded")}
                  >
                    {t(m, "order.stripe_sim_succeed")}
                  </Button>
                  <Button
                    variant="secondary"
                    disabled={busy()}
                    onClick={() => void simulate("failed")}
                  >
                    {t(m, "order.stripe_sim_fail")}
                  </Button>
                </div>
              </section>
            </Match>
            <Match when={a().type === "stripe" && a()}>
              {(s) => <StripePayment m={m} action={s() as StripeAction} onError={failed} />}
            </Match>
          </Switch>
        )}
      </Show>
      <Show when={p().can_retry}>
        <div>
          <Button
            variant="primary"
            loading={busy()}
            onClick={() => void go(`${base}/payment-attempts`)}
          >
            {t(m, "order.payment_retry")}
          </Button>
        </div>
      </Show>
      <Show
        when={p().can_pay && open() && leavesThePage(p().method) && !p().at_bank && p().attempt}
      >
        {(a) => (
          <div>
            <Button
              variant="secondary"
              loading={busy()}
              onClick={() => void go(`${base}/payment-attempts/${a().id}/init`)}
            >
              {t(m, "order.payment_continue")}
            </Button>
          </div>
        )}
      </Show>
      <Show when={(open() || p().can_retry) && error()}>
        <p role="alert" class="text-sm text-sale">
          {error()}
        </p>
      </Show>
    </HydratedControls>
  );
}

const leavesThePage = (method: OrderPayment["method"]) =>
  ["fake", "payu", "tatrapay", "paypal", "besteron", "gopay"].includes(method);

/** PayPal names the payer on the way back only when they agreed; we still have to take the money. */
const agreedAtPayPal = (method: OrderPayment["method"], search: string) =>
  method === "paypal" && new URLSearchParams(search).has("PayerID");

type StripeAction = Extract<NextAction, { type: "stripe" }>;

/** The real Payment Element (a real Stripe key is configured). */
function StripePayment(props: { m: M; action: StripeAction; onError: (e: string) => void }) {
  let host: HTMLDivElement | undefined;
  const [ready, setReady] = createSignal(false);
  const [paying, setPaying] = createSignal(false);
  let stripe: StripeJs | undefined;
  let elements: StripeElements | undefined;
  onMount(async () => {
    try {
      stripe = await loadStripe(props.action.publishable_key, props.action.account_id);
      const dark = getComputedStyle(document.documentElement).colorScheme === "dark";
      elements = stripe.elements({
        clientSecret: props.action.client_secret,
        appearance: { theme: dark ? "night" : "stripe" },
      });
      if (host) elements.create("payment", { wallets: { link: "never" } }).mount(host);
      setReady(true);
    } catch {
      props.onError(t(props.m, "order.payment_not_loaded"));
    }
  });
  async function pay(e: SubmitEvent) {
    e.preventDefault();
    if (!stripe || !elements) return;
    setPaying(true);
    // Stripe redirects back here; the page then polls until the webhook confirms (A11).
    const r = await stripe.confirmPayment({
      elements,
      confirmParams: { return_url: location.href.split("?")[0] ?? location.href },
    });
    setPaying(false);
    if (r.error) props.onError(r.error.message ?? t(props.m, "checkout.error"));
  }
  return (
    <form class="grid gap-3" onSubmit={(e) => void pay(e)}>
      <Show when={!ready()}>
        <p class="text-sm text-muted-foreground">{t(props.m, "order.stripe_loading")}</p>
      </Show>
      <div ref={host} />
      <div>
        <Button type="submit" variant="primary" loading={paying()} disabled={!ready()}>
          {t(props.m, "order.stripe_pay")}
        </Button>
      </div>
    </form>
  );
}
