import { errors, events } from "./facts.ts";
import { scopes } from "./reference.ts";

/** One row for each name of the code: the build stops when a name has no words or words have no name. */
function rows(names: string[], words: Record<string, string>, what: string): [string, string][] {
  const stale = Object.keys(words).find((name) => !names.includes(name));
  if (stale) throw new Error(`the platform has no ${what} ${stale} any more: scripts/tables.ts`);
  return names.map((name) => {
    const text = words[name];
    if (!text) throw new Error(`describe the ${what} ${name} in scripts/tables.ts`);
    return [name, text];
  });
}

const SCOPES: Record<string, string> = {
  products: "Products, categories, parameters, collections, price lists, prices, pictures",
  inventory: "Stock and its movements",
  orders: "Orders, shipments, labels, invoices, withdrawals. **Holds personal data**",
  customers: "Customer accounts. **Holds personal data**",
  discounts: "Sales and coupons",
  content: "Pages, blog posts, menus, redirects, pictures",
  themes: "Versions of the theme and their source",
};

export function scopeTable(): string {
  const areas = [...new Set(scopes.map((s) => s.split(":")[0] ?? ""))];
  const body = rows(areas, SCOPES, "scope area").map(([area, text]) => {
    const levels = scopes.filter((s) => s.startsWith(`${area}:`)).map((s) => `\`${s}\``);
    return `| ${levels.join("<br>")} | ${text} |`;
  });
  return ["| Scope | Opens |", "|---|---|", ...body].join("\n");
}

const EVENTS: Record<string, string> = {
  "order.created": "A customer placed an order, or staff took one. It may not be paid yet",
  "order.paid": "The payment of an order arrived",
  "order.cancelled": "An order was cancelled, by a person or because nobody paid in time",
  "order.shipped": "The carrier took the parcel",
  "order.refunded": "Money went back to the customer. `full` says whether it was all of it",
  "product.created": "A product was created",
  "product.updated": "A product was saved",
  "product.deleted": "A product was deleted",
  "inventory.changed": "The stock of a variant moved, or the way it is kept changed",
  "customer.created": "A customer made an account",
};

export function eventTable(): string {
  const body = rows(events(), EVENTS, "event").map(([name, text]) => `| \`${name}\` | ${text} |`);
  return ["| Event | When |", "|---|---|", ...body].join("\n");
}

const STAFF_ONLY = [
  "invalid_token",
  "email_not_verified",
  "insufficient_role",
  "reauth_required",
  "tenant_required",
  "not_a_member",
];
const ERRORS: Record<string, string> = {
  invalid_tenant_id: "`X-Tenant-Id` is not a UUID. Leave the header out: the key knows its shop",
  invalid_idempotency_key: "`Idempotency-Key` is empty, too long, or has a space in it",
  missing_token: "There is no `Authorization: Bearer ...` header",
  invalid_api_key: "The key is wrong or was revoked, or the shop is suspended",
  not_for_apps: "No key can do this. A person does it in the admin",
  missing_scope: "The key exists but does not have the scope of this request",
  key_of_another_shop: "`X-Tenant-Id` names another shop than the key",
  not_found: "Nothing with this id in this shop, or no such address",
  method_not_allowed: "The address exists, but not with this method",
  idempotency_conflict: "The same `Idempotency-Key` came with a different body",
  idempotency_in_progress:
    "The first request with this `Idempotency-Key` is still running. Wait and repeat it",
  payload_too_large: "The body is over the limit",
  invalid_body: "The body is not the JSON this request takes. `detail` says where",
  invalid_query: "A parameter in the address is wrong. `detail` says which",
  rate_limited: "Too many requests. Wait as many seconds as `Retry-After` says",
  internal_error: "Our fault. Repeat the request later",
  service_unavailable: "A part of the platform does not answer. Repeat the request later",
};

export function errorTable(): string {
  const all = errors();
  for (const code of STAFF_ONLY)
    if (!all.delete(code)) throw new Error(`the platform has no error ${code} any more`);
  const body = rows([...all.keys()], ERRORS, "error")
    .map(([code, text]) => ({ code, text, status: all.get(code) ?? 0 }))
    .sort((a, b) => a.status - b.status)
    .map(({ code, text, status }) => `| ${status} | \`${code}\` | ${text} |`);
  return ["| Status | `code` | What it means |", "|---|---|---|", ...body].join("\n");
}
