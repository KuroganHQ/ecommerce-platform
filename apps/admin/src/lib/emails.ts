import { t } from "../i18n/index.ts";

export const TEMPLATES = [
  "abandoned_cart",
  "campaign",
  "campaign_test",
  "credit_note",
  "invoice",
  "magic_link",
  "newsletter_confirm",
  "order",
  "order_cancelled",
  "order_change_due",
  "order_changed",
  "order_confirmation",
  "order_delivered",
  "order_refunded",
  "order_shipped",
  "password_changed",
  "payment_reminder",
  "review_invite",
  "staff_invite",
  "staff_order",
  "staff_stock",
  "watch_alert",
  "watch_confirm",
  "withdrawal_link",
  "withdrawal_receipt",
] as const;

/** A mail server's answer in words where it is known, else as it was given. */
export const mailProblem = (answer: string) =>
  /\b5\.1\.1\b/.test(answer) ? t("emails.noMailbox") : answer;

export function emailName(template: string): string {
  const known = TEMPLATES.find((name) => name === template);
  return known ? t(`emails.template_${known}`) : t("emails.template_other");
}
