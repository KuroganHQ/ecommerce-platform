import { BUDGET } from "../../../packages/theme-kit/src/budget.ts";
import {
  CATEGORIES,
  FIELDS,
  MAX_ITEM_SETTINGS,
  MAX_NUMBER,
  MAX_OPTIONS,
  MOST,
  type SettingType,
  TS_TYPE,
  TYPES,
} from "../../../packages/theme-kit/src/components.ts";
import { BASELINE_SECTIONS, REQUIRED_ROUTES } from "../../../packages/theme-kit/src/lint.ts";
import {
  bodyLimit,
  events,
  fieldsOf,
  limits,
  mediaTypes,
  personalData,
  ruleNames,
  sharedErrors,
} from "./facts.ts";
import { bodyOf, exchange, repeatable, routes, scopes } from "./reference.ts";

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
  "order.created":
    "A customer placed an order, or staff or a program created one. It may not be paid yet",
  "order.paid":
    "The payment of an order arrived online or by bank transfer. Cash on delivery does not send it, nor does money for an order that was already cancelled",
  "order.cancelled": "An order was cancelled, by a person or because nobody paid in time",
  "order.shipped": "The parcel left: the carrier took it, or somebody marked the order as shipped",
  "order.refunded":
    "The order became partly or fully refunded. A second partial refund does not send it again",
  "product.created": "A product was created",
  "product.updated": "A product was saved. A new price or a change of stock does not send it",
  "product.deleted": "A product was deleted",
  "inventory.changed": "The stock of a variant moved, or the way it is kept changed",
  "customer.created": "A customer made an account. Customers imported from a file do not send it",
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
  invalid_idempotency_key:
    "`Idempotency-Key` is empty, too long, or has a space or a letter with an accent in it",
  missing_token: "There is no `Authorization: Bearer ...` header",
  invalid_api_key:
    "The key is wrong or was revoked, or the shop is suspended. For the key of an app also: the shop removed the app, or the platform stopped it",
  not_for_apps: "No key can do this. A person does it in the admin",
  missing_scope: "The key exists but does not have the scope of this request",
  key_of_another_shop: "`X-Tenant-Id` names another shop than the key",
  not_found: "Nothing with this id in this shop, or no such address",
  method_not_allowed: "The address exists, but not with this method",
  idempotency_conflict: "The same `Idempotency-Key` came with a different body",
  idempotency_in_progress:
    "The first request with this `Idempotency-Key` is still running. Wait and repeat it",
  payload_too_large:
    "The body is over the [limit](/api/requests/#limits) of this request. Waiting does not help: send less",
  invalid_body: "The body is not the JSON this request takes. `detail` says where",
  invalid_query: "A parameter in the address is wrong. `detail` says which",
  rate_limited: "Too many requests. Wait as many seconds as `Retry-After` says",
  internal_error: "Our fault. Repeat the request later",
  service_unavailable: "A part of the platform does not answer. Repeat the request later",
};

export function errorTable(): string {
  const all = sharedErrors();
  for (const code of STAFF_ONLY)
    if (!all.delete(code)) throw new Error(`the platform has no error ${code} any more`);
  const body = rows([...all.keys()], ERRORS, "error")
    .map(([code, text]) => ({ code, text, status: all.get(code) ?? [] }))
    .sort((a, b) => (a.status[0] ?? 0) - (b.status[0] ?? 0))
    .map(({ code, text, status }) => `| ${status.join(" or ")} | \`${code}\` | ${text} |`);
  return ["| Status | `code` | What it means |", "|---|---|---|", ...body].join("\n");
}

export const repeatableList = () =>
  routes
    .filter(repeatable)
    .map((r) => `- \`${r.method} ${r.path}\``)
    .join("\n");

export function bodyTable(): string {
  const usual = limits["requests.body"];
  const larger = routes
    .filter((r) => bodyOf(r) && bodyLimit(r.path) !== usual)
    .map((r) => `| \`${r.method} ${r.path}\` | ${bodyLimit(r.path)} |`);
  return ["| Body of | At most |", "|---|---|", ...larger, `| any other request | ${usual} |`].join(
    "\n",
  );
}

const EXCHANGE: Record<string, string> = {
  invalid_request: "The body is not a form with these four fields",
  unsupported_grant_type: "`grant_type` is not `authorization_code`",
  invalid_grant:
    "The code is unknown, used, too old, or of another app. Show a page that says to connect again",
  invalid_client: "The client id or the client secret is wrong",
  app_suspended: "The platform stopped the app",
};

export function exchangeErrorTable(): string {
  const all = Object.entries(exchange?.responses ?? {})
    .filter(([status]) => status >= "400")
    .flatMap(([status, r]) => (r.description ?? "").split(", ").map((code) => ({ status, code })));
  const words = rows(
    all.map((e) => e.code),
    EXCHANGE,
    "error of /oauth/token",
  );
  return [
    "| Status | `code` | What it means |",
    "|---|---|---|",
    ...words.map(([code, text], i) => `| ${all[i]?.status} | \`${code}\` | ${text} |`),
  ].join("\n");
}

export const personalList = () =>
  personalData()
    .map(({ event, field }) => `\`${field}\` of \`${event}\``)
    .join(", ");

const listed = (names: readonly string[]) => names.map((n) => `\`${n}\``).join(", ");

const TYPE_WORDS: Record<SettingType, [fills: string, use?: string]> = {
  text: ["One line for each language"],
  multiline: [
    `Plain text for each language, at most ${limits["components.lines"]} lines`,
    "one for each line",
  ],
  rich_text: [
    `Formatted text for each language, at most ${limits["components.html"]} characters with its HTML`,
    "show it with `Prose`",
  ],
  image: [
    "A picture, and a description or a note that it is only decoration",
    "show it with `imageAttrs()`",
  ],
  url: ["A page of the shop, or an `https:`, `mailto:` or `tel:` address"],
  button: [
    `A label for each language, at most ${limits["components.button"]} characters, and an address`,
  ],
  select: [`One of 2 to ${MAX_OPTIONS} options`, "the chosen `value`"],
  toggle: ["On or off"],
  number: [
    `A whole number from your \`min\` to your \`max\`, both within ${MAX_NUMBER} below and above zero`,
  ],
  products: ["Products", "those that can be bought now. Show them with `ProductGrid`"],
  category: ["A category of the shop"],
  list: ["Items with settings of their own", "an array of objects"],
};
const SPELLED_OUT = ["Link", "CategoryTile"];

function ownField(type: SettingType, field: string): string {
  if (field === "item") return `\`item\` (1 to ${MAX_ITEM_SETTINGS} settings)`;
  if (field !== "max" || !MOST[type]) return `\`${field}\``;
  const unit = type === "text" || type === "multiline" ? " characters" : "";
  return `\`max\` (at most ${MOST[type]}${unit})`;
}

export function settingTable(): string {
  const body = TYPES.map((type) => {
    const [fills, use] = TYPE_WORDS[type];
    const code = type === "select" || type === "list" ? undefined : TS_TYPE[type];
    const spelled = code && SPELLED_OUT.includes(code) ? fieldsOf(code) : code;
    const gets = [spelled && `\`${spelled.replaceAll("|", "\\|")}\``, use].filter(Boolean);
    const own = FIELDS[type].map((field) => ownField(type, field));
    return `| \`${type}\` | ${fills} | ${own.join(", ")} | ${gets.join(", ")} |`;
  });
  return [
    "| Type | What the shop fills in | Its own fields | What your file gets |",
    "|---|---|---|---|",
    ...body,
  ].join("\n");
}

export const categoryList = () => listed(CATEGORIES);
export const mediaList = () => listed(mediaTypes());
export const requiredRoutes = () => listed(REQUIRED_ROUTES);
export const requiredSections = () => listed(BASELINE_SECTIONS);

const RULE_WORDS: Record<string, string> = {
  "foreign-fetch": "`fetch` to another site. Data comes from `@platform/storefront-sdk`",
  "remote-import": "`import` from an address on the internet",
  websocket: "`WebSocket` and `EventSource`",
  eval: "`eval` and `new Function`",
  "inline-script": "`<script is:inline>`",
  "inline-handler": 'attributes such as `onclick="..."`',
  "cloudflare-env": "`cloudflare:` modules, except `cloudflare:workers`",
  "client-visible": "`client:visible`. Use `client:idle`",
  "cookie-access": "`document.cookie`. The platform looks after consent",
  "set-html":
    "`set:html` with anything else than `description_html` or `content_html`, which the platform cleaned, or `jsonLd()`",
  "required-route": "A page that has to stay is missing",
  "required-section": "A section that has to stay is missing",
  tokens: "`theme.tokens.json` is missing or has a wrong value",
  component: "The two files of a [component](/themes/components/) are not right",
  presets:
    "A layout or a picture that a ready-made theme needs is missing, or a file in `src/theme/` is wrong",
  "locked-deps": "`package.json` differs from the platform's in more than its `name`",
  "locked-files": "`astro.config.mjs` or `tsconfig.json` differs from the platform's",
  "content-config": "A content collection of Astro. Data comes from `@platform/storefront-sdk`",
};

export function ruleTable(): string {
  const body = rows(ruleNames(), RULE_WORDS, "theme rule").map(
    ([id, text]) => `| \`${id}\` | ${text} |`,
  );
  return ["| Rule | What it finds |", "|---|---|", ...body].join("\n");
}

export function budgetTable(): string {
  const kb = (bytes: number) => `${bytes / 1024} kB`;
  return [
    "| What | At most |",
    "|---|---|",
    `| Time until the largest picture or text shows (LCP) | ${BUDGET.lcpMs / 1000} s |`,
    `| Time in which the page does not react (TBT) | ${BUDGET.tbtMs} ms |`,
    `| How much things jump around (CLS) | ${BUDGET.cls} |`,
    `| JavaScript, packed | ${kb(BUDGET.jsGzip.default)}, home page ${kb(BUDGET.jsGzip.home)} |`,
    `| Data calls for one page | ${BUDGET.maxSubrequests} |`,
    `| Other sites contacted | ${BUDGET.thirdPartyOrigins || "none"} |`,
    `| Serious or critical accessibility problems (axe) | ${BUDGET.axeSeriousOrCritical || "none"} |`,
  ].join("\n");
}
