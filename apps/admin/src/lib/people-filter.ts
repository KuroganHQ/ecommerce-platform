import { LOCALES } from "../i18n/index.ts";
import type { Schemas } from "./api.ts";
import { type Filter, type Params, present, reader } from "./filter-params.ts";

export type CustomerFilter = Filter<Schemas["CustomerFilter"]>;
export type SubscriberFilter = Filter<Schemas["SubscriberFilter"]>;

export const SUBSCRIBER_STATUSES: readonly Schemas["Status"][] = [
  "subscribed",
  "pending",
  "unsubscribed",
  "bounced",
  "complained",
];
export const SUBSCRIBER_SOURCES: readonly Schemas["SubscriberSource"][] = [
  "form",
  "resubscribe",
  "import",
];

export function customerFilter(params: Params): CustomerFilter {
  const read = reader(params);
  return present({
    q: read.text("q"),
    signed_up_from: read.day("signed_up_from"),
    signed_up_to: read.day("signed_up_to"),
    locale: read.known("locale", LOCALES),
    bought: read.yesNo("bought"),
    last_order_from: read.day("last_order_from"),
    last_order_to: read.day("last_order_to"),
    orders_min: read.whole("orders_min"),
    orders_max: read.whole("orders_max"),
    ...read.amount("spent_min", "spent_max"),
    newsletter: read.yesNo("newsletter"),
  });
}

export function subscriberFilter(params: Params): SubscriberFilter {
  const read = reader(params);
  return present({
    q: read.text("q"),
    status: read.known("status", SUBSCRIBER_STATUSES),
    locale: read.known("locale", LOCALES),
    market_id: read.ids("market_id"),
    source: read.known("source", SUBSCRIBER_SOURCES),
    confirmed_from: read.day("confirmed_from"),
    confirmed_to: read.day("confirmed_to"),
  });
}
