import type { Schemas } from "./api.ts";
import { dayBounds } from "./audit.ts";
import { TEMPLATES } from "./emails.ts";
import { type Filter, type Params, present, reader } from "./filter-params.ts";

type Area = Schemas["AuditArea"];
export type LogFilter = { q?: string; who?: string[]; area?: Area[]; from?: string; to?: string };
export type EmailFilter = Omit<Filter<Schemas["MessageFilter"]>, "to"> & { q?: string };

export const AREAS: readonly Area[] = [
  "orders",
  "products",
  "customers",
  "marketing",
  "discounts",
  "store",
  "analytics",
  "settings",
  "team",
  "data",
  "assistant",
];
export const EMAIL_STATUSES: readonly Schemas["MessageStatus"][] = [
  "pending",
  "sending",
  "accepted",
  "uncertain",
  "failed",
];
export const EMAIL_STREAMS = ["transactional", "marketing"] as const;

export function logFilter(params: Params): LogFilter {
  const read = reader(params);
  return present({
    q: read.text("q"),
    who: read.several("who", Boolean),
    area: read.known("area", AREAS),
    from: read.day("from"),
    to: read.day("to"),
  });
}

export const logAsked = ({ who, from, to, ...rest }: LogFilter) =>
  present({ ...rest, actor: who, ...dayBounds(from ?? "", to ?? "") });

export function emailFilter(params: Params): EmailFilter {
  const read = reader(params);
  const stream = EMAIL_STREAMS.find((s) => s === read.text("stream"));
  return present({
    q: read.text("q"),
    status: read.known("status", EMAIL_STATUSES),
    stream,
    template: read.known("template", TEMPLATES),
    created_from: read.day("created_from"),
    created_to: read.day("created_to"),
  });
}

export const emailsAsked = ({ q, ...rest }: EmailFilter) => ({ ...rest, ...(q && { to: q }) });
