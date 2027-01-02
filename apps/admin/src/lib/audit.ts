import { contentLocales, formatDateTime, languageInText, plural, t } from "../i18n/index.ts";
import type { Schemas } from "./api.ts";
import { emailName } from "./emails.ts";
import { carrierName } from "./modules.ts";

type Entry = Schemas["AuditEntry"];
type Fields = Record<string, unknown>;

const fields = (v: unknown): Fields | undefined =>
  typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Fields) : undefined;
const text = (v: unknown): string | undefined => (typeof v === "string" && v ? v : undefined);
const pick = <K extends string>(keys: readonly K[], v: unknown): K | undefined =>
  keys.find((k) => k === v);

const SOURCES: Record<string, string> = { heureka: "Heureka", google: "Google Merchant" };

const RECORD_PAGES: Record<string, string> = {
  order: "/orders",
  product: "/products",
  price_list: "/price-lists",
  campaign: "/marketing/campaigns",
  experiment: "/experiments",
  page: "/content/pages",
};
const NAMED_BY_SERVER = [
  ...Object.keys(RECORD_PAGES),
  "category",
  "review",
  "segment",
  "staff_member",
  "variant",
  "webhook_subscription",
  "api_key",
];
const RUN_PAGES: Record<string, string> = {
  import_run: "/imports",
  data_import: "/data/imports",
  shop_move: "/move",
  flow_run: "/marketing/flows/runs",
};
const LIST_PAGES: Record<string, string> = {
  ad_platform: "/settings/ad-tracking",
  assistant_access: "/settings/shopping-assistants",
  google_sign_in: "/settings/customer-sign-in",
  api_key: "/settings/developers",
  app: "/apps",
  ai_glossary: "/settings/ai",
  ai_settings: "/settings/ai",
  ai_theme_run: "/themes",
  bank_account: "/settings/payments",
  brand: "/settings/brand",
  bank_transaction: "/payments/bank",
  carrier_account: "/settings/modules",
  category: "/categories",
  checkout_origin: "/settings/checkout-origins",
  collection: "/collections",
  coupon: "/coupons",
  data_export: "/data/privacy",
  ecomail: "/settings/ecomail",
  dispatch_calendar: "/settings/shipping",
  email_settings: "/settings/email-branding",
  email_suppression: "/settings/emails",
  email_template_text: "/settings/email-branding",
  flow: "/marketing/flows",
  heureka_account: "/settings/heureka",
  insight_signal: "/insights",
  invoice: "/orders",
  legal_entity: "/content/legal",
  look: "/themes",
  low_stock_limit: "/settings/staff-emails",
  domain: "/settings/domains",
  market: "/markets",
  menu: "/content/menus",
  parameter: "/parameters",
  payment_method: "/settings/payments",
  recommendation_settings: "/settings/recommendations",
  redirect: "/content/redirects",
  review: "/marketing/reviews",
  sale: "/sales",
  search: "/settings/search",
  search_console: "/insights/google",
  segment: "/marketing/segments",
  shipping_method: "/settings/shipping",
  staff_member: "/staff",
  stripe_account: "/settings/payments",
  tax_profile: "/settings/tax",
  theme_github: "/themes/github",
  theme_revision: "/themes",
  webhook_delivery: "/settings/webhooks",
  webhook_subscription: "/settings/webhooks",
};
const GONE = /\.(deleted?|removed?)$/;

function translated(o: Fields): string | undefined {
  const names = fields(o.name_i18n) ?? fields(o.title_i18n) ?? {};
  const translations = Array.isArray(o.translations) ? o.translations.map(fields) : [];
  for (const l of contentLocales()) {
    const found = translations.find((x) => x?.locale === l);
    const name = text(names[l]) ?? text(found?.name) ?? text(found?.title);
    if (name) return name;
  }
  return undefined;
}

function recordName(e: Entry): string | undefined {
  const missing =
    e.entity_id && NAMED_BY_SERVER.includes(e.entity) && !GONE.test(e.action)
      ? t("audit.deleted")
      : undefined;
  return e.record?.label ?? nameInChange(e) ?? missing;
}

function nameInChange(e: Entry): string | undefined {
  const diff = fields(e.diff) ?? {};
  const id = e.entity_id ?? "";
  switch (e.entity) {
    case "payment_method": {
      const kind = pick(
        [
          "fake",
          "stripe",
          "payu",
          "tatrapay",
          "paypal",
          "besteron",
          "gopay",
          "bank_transfer",
          "cod",
        ],
        diff.kind,
      );
      return kind && t(`paymentKinds.${kind}`);
    }
    case "ad_platform": {
      const platform = pick(["meta", "ga4", "google_ads", "sklik"], id);
      return platform && t(`adTracking.platforms.${platform}`);
    }
    case "heureka_account":
      return `Heureka.${id}`;
    case "flow": {
      const kind = pick(["abandoned_cart", "watchdog", "review_invite"], id);
      return kind && t(`flows.kind_${kind}`);
    }
    case "email_template_text": {
      const [name = "", locale = ""] = id.split(":");
      return `${emailName(name)} (${languageInText(locale)})`;
    }
    case "data_import": {
      const kind = pick(["customers", "orders", "subscribers"], diff.kind);
      return kind && t(`data.kind_${kind}`);
    }
    case "import_run":
      return SOURCES[String(diff.source)] ?? text(diff.url);
    case "carrier_account":
      return carrierName(id);
    case "theme_revision":
      return typeof diff.number === "number"
        ? t("audit.version", { number: diff.number })
        : undefined;
    case "domain":
    case "checkout_origin":
    case "email_suppression":
    case "search_console":
    case "theme_github":
      return id;
  }
  const o = fields(diff.after) ?? fields(diff.before) ?? diff;
  return (
    translated(o) ??
    text(o.name) ??
    text(o.code) ??
    text(o.from_path) ??
    text(o.url) ??
    text(o.filename) ??
    text(o.email)
  );
}

function recordPage(e: Entry): string | undefined {
  if (GONE.test(e.action)) return undefined;
  if (e.entity === "variant")
    return e.record?.product_id ? `/products/${e.record.product_id}` : undefined;
  const record = e.record?.page_kind === "blog_post" ? "/content/blog" : RECORD_PAGES[e.entity];
  if (record) return e.record ? `${record}/${e.entity_id}` : undefined;
  const run = RUN_PAGES[e.entity];
  return run && e.entity_id ? `${run}/${e.entity_id}` : LIST_PAGES[e.entity];
}

const onOff = (enabled: unknown) =>
  typeof enabled === "boolean" ? t(enabled ? "audit.on" : "audit.off") : undefined;
const role = (v: unknown) => {
  const known = pick(["owner", "admin", "staff"], v);
  return known && t(`roles.${known}`);
};
const change = (from: unknown, to: unknown) =>
  from === undefined || to === undefined ? undefined : `${from} → ${to}`;

function detail(e: Entry): string | undefined {
  const diff = fields(e.diff) ?? {};
  const [before, after] = [fields(diff.before), fields(diff.after)];
  switch (e.action) {
    case "inventory.adjusted":
      return change(before?.on_hand, after?.on_hand);
    case "staff.role_changed":
      return change(role(diff.from), role(diff.to));
    case "staff.invited":
      return role(diff.role);
    case "review.moderated": {
      const to = pick(["pending", "published", "rejected", "hidden"], diff.to);
      return to && t(`reviews.status_${to}`);
    }
    case "payment_method.configured":
      return onOff(fields(diff.input)?.enabled);
    case "flows.configured":
      return onOff(diff.enabled);
    case "ad_platform.updated":
      return onOff(after?.enabled);
    case "checkout_origin.mode_switched": {
      const to = pick(["isolated", "same_origin"], diff.to);
      return to && t(`checkoutOrigins.${to}`);
    }
    case "campaign.schedule":
      return (
        text(diff.scheduled_at) &&
        t("audit.scheduledFor", { at: formatDateTime(String(diff.scheduled_at)) })
      );
    case "variant_prices.upserted":
      return Array.isArray(diff.changes) ? plural("audit.prices", diff.changes.length) : undefined;
    case "subscriber.export":
      return typeof diff.rows === "number" ? plural("audit.people", diff.rows) : undefined;
    case "bank_transaction.exported":
    case "payment_exception.exported":
    case "withdrawal.exported":
    case "archived_order.exported":
    case "coupon.exported":
    case "sale.exported":
    case "review.exported":
    case "email.exported":
    case "activity.exported":
      return typeof diff.rows === "number" ? plural("lists.rows", diff.rows) : undefined;
    case "customer.exported":
      return typeof diff.rows === "number" ? plural("customers.count", diff.rows) : undefined;
    case "order.exported":
      return typeof diff.rows === "number" ? plural("orders.count", diff.rows) : undefined;
    case "invoice.exported":
      return typeof diff.rows === "number" ? plural("pohoda.documents", diff.rows) : undefined;
    case "product.exported":
      return typeof diff.rows === "number" ? plural("products.count", diff.rows) : undefined;
    case "inventory.exported":
      return typeof diff.rows === "number" ? plural("products.variants", diff.rows) : undefined;
    default:
      return undefined;
  }
}

export interface Sentence {
  did: string;
  record: string | undefined;
  href: string | undefined;
  detail: string | undefined;
}

const PAYMENT_PROVIDERS = ["payu", "tatrapay", "paypal", "besteron", "gopay"];

function deed(e: Entry): string | undefined {
  const diff = fields(e.diff);
  const kind = fields(diff?.after ?? diff?.before)?.kind ?? e.record?.page_kind;
  const change = pick(["created", "updated", "deleted"], e.action.replace("page.", ""));
  if (change && kind === "blog_post") return t(`audit.didArticle.${change}`);
  const step = pick(
    ["updated", "removed", "switched_on", "switched_off"],
    e.action.replace("carrier_account.", ""),
  );
  if (step && e.entity === "carrier_account" && PAYMENT_PROVIDERS.includes(e.entity_id ?? ""))
    return t(`audit.didProvider.${step}`);
  return t(`audit.did.${e.action}`);
}

export function sentence(e: Entry): Sentence {
  const did = deed(e);
  return did
    ? { did, record: recordName(e), href: recordPage(e), detail: detail(e) }
    : { did: t("audit.other"), record: undefined, href: undefined, detail: undefined };
}

const isAutomatic = (actor: string) => actor === "seed" || /^(system|import:|move:)/.test(actor);

export function actorName(
  e: Pick<Entry, "actor" | "actor_email" | "actor_key">,
  me: string | undefined,
): string {
  if (e.actor === me) return t("audit.you");
  if (e.actor_email) return e.actor_email;
  if (e.actor_key) return t("audit.apiKey", { name: e.actor_key });
  if (e.actor === "platform") return t("audit.platform");
  if (e.actor === "stripe") return "Stripe";
  if (e.actor === "payu") return "PayU";
  if (e.actor === "github") return "GitHub";
  return isAutomatic(e.actor) ? t("audit.automatic") : t("audit.former");
}

export const peopleOptions = (people: Schemas["AuditPerson"][], me: string | undefined) =>
  people
    .filter((p) => !isAutomatic(p.actor))
    .map((p) => {
      const name = actorName(p, p.actor_email ? undefined : me);
      const label =
        name === t("audit.former")
          ? t("audit.formerUntil", { at: formatDateTime(p.last_at) })
          : name;
      const mine = p.actor === me && p.actor_email;
      return { value: p.actor, label: mine ? `${label} (${t("staff.you")})` : label };
    });
