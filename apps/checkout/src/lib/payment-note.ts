import { t } from "@platform/storefront-sdk/format";
import type { OrderPayment } from "@platform/storefront-sdk/types";

export function paymentName(
  m: Record<string, string>,
  payment: Pick<OrderPayment, "method" | "paid_with">,
) {
  const used = `payment.${payment.paid_with}`;
  return t(m, used in m ? used : `payment.${payment.method}`);
}

export function paymentNote({
  status,
  method,
  change,
  attempt,
  checking_until,
  at_bank,
}: Pick<OrderPayment, "status" | "method" | "change" | "attempt" | "checking_until" | "at_bank">) {
  if (checking_until) return "order.payment_checking";
  if (at_bank) return at_bank.accepted ? "order.payment_accepted" : "order.payment_at_bank";
  if (change) return attempt?.status === "failed" ? "order.payment_failed" : null;
  if (status === "paid") return "order.payment_paid";
  if (status === "partially_refunded" || status === "refunded") return null;
  if (method === "cod") return "order.cod_note";
  if (status === "expired") return "order.payment_expired";
  if (status === "failed") return "order.payment_failed";
  if (method === "bank_transfer") return "order.bank_transfer_note";
  return "order.payment_waiting";
}
