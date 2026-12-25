import { onMount } from "solid-js";
import { orderPaidFrom } from "../lib/payment-return";

/** Takes the browser that started the payment back to its order. */
export default function PaymentReturn() {
  onMount(() => {
    const order = orderPaidFrom(location.search);
    if (order) location.replace(order);
  });
  return null;
}
