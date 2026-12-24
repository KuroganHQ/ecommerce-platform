import type { OrderPayment } from "@platform/storefront-sdk/types";

export function paymentNote({ status, method }: Pick<OrderPayment, "status" | "method">) {
  if (status === "paid") return "order.payment_paid";
  if (status === "partially_refunded" || status === "refunded") return null;
  if (method === "cod") return "order.cod_note";
  if (status === "expired") return "order.payment_expired";
  if (status === "failed") return "order.payment_failed";
  if (method === "bank_transfer") return "order.bank_transfer_note";
  return "order.payment_waiting";
}
