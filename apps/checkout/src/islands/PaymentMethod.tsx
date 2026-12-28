import type { OrderPayment } from "@platform/storefront-sdk/types";
import { createSignal } from "solid-js";
import { paymentName } from "../lib/payment-note";

export const [livePayment, setLivePayment] = createSignal<OrderPayment>();

export default function PaymentMethod(props: {
  m: Record<string, string>;
  initial: Pick<OrderPayment, "method" | "paid_with">;
}) {
  return <>{paymentName(props.m, livePayment() ?? props.initial)}</>;
}
