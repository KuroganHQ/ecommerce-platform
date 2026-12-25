import { onMount } from "solid-js";
import { orderPaidFrom } from "../lib/payment-return";

export default function PaymentReturn() {
  onMount(() => {
    const order = orderPaidFrom(location.search);
    if (order) location.replace(order);
  });
  return null;
}
