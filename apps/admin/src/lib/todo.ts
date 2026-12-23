import type { PluralKey, TextKey } from "../i18n/index.ts";
import type { Schemas } from "./api.ts";
import { type Access, canOpen } from "./nav.ts";

export interface TodoRow {
  href: string;
  text: PluralKey;
  count: number;
  detail?: { text: TextKey; date: string };
}

export function todoRows(todo: Schemas["Todo"], access: Access): TodoRow[] {
  const detail = (text: TextKey, date: string | null | undefined) =>
    date ? { text, date } : undefined;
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
      detail: detail("home.refundDue", todo.next_refund_due_at),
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
