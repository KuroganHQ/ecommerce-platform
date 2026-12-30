import { t } from "../i18n/index.ts";
import type { Schemas } from "./api.ts";

export type WebhookEvent = NonNullable<Schemas["AppDraft"]["events"]>[number];

export const GROUPS = ["order", "product", "inventory", "customer"] as const;
export const EVENTS = [
  "order.created",
  "order.paid",
  "order.cancelled",
  "order.shipped",
  "order.refunded",
  "product.created",
  "product.updated",
  "product.deleted",
  "inventory.changed",
  "customer.created",
] as const satisfies readonly WebhookEvent[];

export function groupLabel(group: string): string {
  const known = GROUPS.find((g) => g === group);
  return known ? t(`webhooks.groups.${known}`) : group;
}

export function eventName(event: string): string {
  const known = EVENTS.find((e) => e === event);
  return known ? t(`webhooks.names.${known}`) : event;
}
