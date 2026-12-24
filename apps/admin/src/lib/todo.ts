import type { PluralKey, TextKey } from "../i18n/index.ts";
import type { Schemas } from "./api.ts";
import { type Access, canOpen } from "./nav.ts";
import { daysLate } from "./orders.ts";

export interface TodoRow {
  href: string;
  text: PluralKey;
  count: number;
  detail?: { text: TextKey; date: string; late?: undefined } | { late: number; date?: undefined };
}

export function todoRows(todo: Schemas["Todo"], access: Access, now = new Date()): TodoRow[] {
  const detail = (text: TextKey, date: string | null | undefined) =>
    date ? { text, date } : undefined;
  const refundDue = () => {
    const due = todo.next_refund_due_at;
    return due && new Date(due) < now
      ? { late: daysLate(due, now) }
      : detail("home.refundDue", due);
  };
  const rows: TodoRow[] = [
    {
      href: "/orders?to_ship=true",
      text: "home.ordersToShip",
      count: todo.orders_to_ship,
      detail: detail("home.oldest", todo.oldest_order_at),
    },
    {
      href: "/payments/exceptions",
      text: "home.paymentExceptions",
      count: todo.payment_exceptions,
    },
    {
      href: "/withdrawals",
      text: "home.withdrawals",
      count: todo.withdrawals,
      detail: refundDue(),
    },
    {
      href: "/marketing/reviews",
      text: "home.reviews",
      count: todo.reviews,
      detail: detail("home.oldest", todo.oldest_review_at),
    },
  ];
  return rows.filter((row) => row.count > 0 && canOpen(row.href.replace(/\?.*/, ""), access));
}
