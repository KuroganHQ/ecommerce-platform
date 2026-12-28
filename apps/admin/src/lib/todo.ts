import type { IconName } from "@platform/ui";
import type { PluralKey, TextKey } from "../i18n/index.ts";
import type { Schemas } from "./api.ts";
import { type Access, canOpen, locate } from "./nav.ts";
import { daysLate } from "./orders.ts";

export interface TodoRow {
  href: string;
  icon: IconName;
  text: PluralKey;
  action: TextKey;
  count: number;
  detail?: { text: TextKey; date: string; late?: undefined } | { late: number; date?: undefined };
}

const pathOf = (row: TodoRow) => row.href.replace(/\?.*/, "");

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
      icon: "box",
      text: "home.ordersToShip",
      action: "home.ship",
      count: todo.orders_to_ship,
      detail: detail("home.oldest", todo.oldest_order_at),
    },
    {
      href: "/payments/exceptions",
      icon: "banknote",
      text: "home.paymentExceptions",
      action: "home.checkPayments",
      count: todo.payment_exceptions,
    },
    {
      href: "/withdrawals",
      icon: "undo",
      text: "home.withdrawals",
      action: "home.handleReturns",
      count: todo.withdrawals,
      detail: refundDue(),
    },
    {
      href: "/products?status=active&stock=low&allow_backorder=false",
      icon: "package",
      text: "home.productsToRestock",
      action: "home.restock",
      count: todo.products_to_restock,
    },
    {
      href: "/marketing/reviews",
      icon: "star",
      text: "home.reviews",
      action: "home.approveReviews",
      count: todo.reviews,
      detail: detail("home.oldest", todo.oldest_review_at),
    },
  ];
  return rows.filter((row) => row.count > 0 && canOpen(pathOf(row), access));
}

const total = (rows: readonly TodoRow[]) => rows.reduce((sum, row) => sum + row.count, 0);

export function waitingCounts(rows: readonly TodoRow[]) {
  return {
    page: (href: string) => total(rows.filter((row) => pathOf(row) === href)),
    section: (id: string) => total(rows.filter((row) => locate(pathOf(row)).section?.id === id)),
  };
}

export function greeting(rows: readonly TodoRow[]): { text: PluralKey; count: number } | undefined {
  const orders = rows.find((row) => row.text === "home.ordersToShip");
  if (orders) return { text: "home.greetOrders", count: orders.count };
  return rows.length > 0 ? { text: "home.greetOther", count: total(rows) } : undefined;
}
