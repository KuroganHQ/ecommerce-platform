import type { IconName } from "@platform/ui";
import type { TextKey } from "../i18n/index.ts";
import type { ChatPage } from "./ai.ts";
import { hasRole, type Role } from "./api.ts";

export type NavArea = "shop" | "settings";

export interface NavPage {
  href: string;
  label: TextKey;
  min: Role;
  chatPage: ChatPage | null;
  /** Platform operators only (`me.is_superadmin`), whatever their shop role. */
  superadmin?: boolean;
  searchConsole?: boolean;
  hint?: TextKey;
}

interface Section {
  id: string;
  icon: IconName;
  label: TextKey;
  pages: readonly [NavPage, ...NavPage[]];
}

export type NavSection =
  | (Section & { area: "shop" })
  | (Section & { area: "settings"; description: TextKey });

export interface Access {
  role: Role | undefined;
  superadmin: boolean;
  searchConsole?: boolean;
}

export const settingsOverview: NavPage = {
  href: "/settings",
  chatPage: null,
  label: "nav.allSettings",
  min: "staff",
};

export const accountSecurity: NavPage = {
  href: "/account/security",
  chatPage: null,
  label: "nav.security",
  min: "staff",
};

export const sections: readonly NavSection[] = [
  {
    id: "home",
    area: "shop",
    icon: "home",
    label: "nav.home",
    pages: [{ href: "/", chatPage: "home", label: "nav.home", min: "staff" }],
  },
  {
    id: "orders",
    area: "shop",
    icon: "list-task",
    label: "orders.title",
    pages: [
      { href: "/orders", chatPage: "orders", label: "orders.title", min: "staff" },
      {
        href: "/withdrawals",
        chatPage: "withdrawals",
        label: "fulfillment.withdrawals",
        min: "staff",
      },
      {
        href: "/payments/exceptions",
        chatPage: "payment_exceptions",
        label: "nav.exceptions",
        min: "staff",
      },
      { href: "/payments/bank", chatPage: "bank_transactions", label: "nav.bank", min: "staff" },
      {
        href: "/data/archived-orders",
        chatPage: "archived_orders",
        label: "data.archive",
        min: "staff",
      },
    ],
  },
  {
    id: "products",
    area: "shop",
    icon: "package",
    label: "nav.products",
    pages: [
      { href: "/products", chatPage: "products", label: "nav.products", min: "staff" },
      { href: "/categories", chatPage: "categories", label: "nav.categories", min: "staff" },
      { href: "/collections", chatPage: "collections", label: "nav.collections", min: "staff" },
      { href: "/inventory", chatPage: "inventory", label: "nav.inventory", min: "staff" },
      { href: "/parameters", chatPage: "parameters", label: "nav.parameters", min: "staff" },
    ],
  },
  {
    id: "customers",
    area: "shop",
    icon: "user",
    label: "customers.title",
    pages: [
      { href: "/customers", chatPage: "customers", label: "customers.title", min: "staff" },
      { href: "/marketing/segments", chatPage: "segments", label: "nav.segments", min: "staff" },
      {
        href: "/marketing/subscribers",
        chatPage: "subscribers",
        label: "nav.subscribers",
        min: "staff",
      },
    ],
  },
  {
    id: "marketing",
    area: "shop",
    icon: "bullhorn",
    label: "nav.marketing",
    pages: [
      { href: "/marketing/campaigns", chatPage: "campaigns", label: "nav.campaigns", min: "staff" },
      { href: "/marketing/flows", chatPage: "flows", label: "nav.flows", min: "staff" },
      { href: "/marketing/reviews", chatPage: "reviews", label: "nav.reviews", min: "staff" },
    ],
  },
  {
    id: "discounts",
    area: "shop",
    icon: "tag",
    label: "nav.discounts",
    pages: [
      { href: "/sales", chatPage: "sales", label: "sales.title", min: "staff" },
      { href: "/coupons", chatPage: "coupons", label: "nav.coupons", min: "staff" },
      { href: "/price-lists", chatPage: "price_lists", label: "nav.priceLists", min: "staff" },
    ],
  },
  {
    id: "store",
    area: "shop",
    icon: "template",
    label: "nav.onlineStore",
    pages: [
      { href: "/themes", chatPage: "theme", label: "nav.themes", min: "staff" },
      { href: "/themes/look", chatPage: "look", label: "themes.tokens", min: "staff" },
      { href: "/themes/code", chatPage: "theme_code", label: "themes.code.title", min: "admin" },
      { href: "/home-page", chatPage: "home_page", label: "nav.homePage", min: "staff" },
      { href: "/content/pages", chatPage: "content_pages", label: "content.pages", min: "staff" },
      { href: "/content/blog", chatPage: "blog", label: "content.blog", min: "staff" },
      { href: "/content/menus", chatPage: "menus", label: "content.menus", min: "staff" },
      { href: "/content/redirects", chatPage: "redirects", label: "redirects.title", min: "staff" },
      {
        href: "/settings/search",
        chatPage: "search_synonyms",
        label: "content.search",
        min: "staff",
      },
      {
        href: "/settings/recommendations",
        chatPage: "recommendations",
        label: "nav.recommendations",
        min: "staff",
      },
      {
        href: "/settings/shopping-assistants",
        chatPage: "shopping_assistants",
        label: "nav.shoppingAssistants",
        min: "staff",
      },
    ],
  },
  {
    id: "analytics",
    area: "shop",
    icon: "chart",
    label: "nav.analytics",
    pages: [
      { href: "/analytics", chatPage: "dashboard", label: "dashboard.title", min: "staff" },
      { href: "/insights", chatPage: "insights", label: "nav.insights", min: "staff" },
      {
        href: "/insights/google",
        chatPage: "search_console",
        label: "nav.googleSearches",
        min: "staff",
        searchConsole: true,
      },
      { href: "/experiments", chatPage: "experiments", label: "nav.experiments", min: "admin" },
    ],
  },
  {
    id: "apps",
    area: "shop",
    icon: "apps",
    label: "nav.apps",
    pages: [{ href: "/apps", chatPage: "apps", label: "nav.apps", min: "staff" }],
  },
  {
    id: "platform",
    area: "shop",
    icon: "admin",
    label: "nav.platform",
    pages: [
      { href: "/platform/jobs", chatPage: null, label: "nav.jobs", min: "staff", superadmin: true },
      {
        href: "/platform/apps",
        chatPage: null,
        label: "nav.platformApps",
        min: "staff",
        superadmin: true,
      },
    ],
  },
  {
    id: "shop",
    area: "settings",
    icon: "building",
    label: "nav.topics.shop",
    description: "nav.topics.shopDesc",
    pages: [
      { href: "/settings/brand", chatPage: "brand", label: "nav.brand", min: "staff" },
      { href: "/markets", chatPage: "markets", label: "nav.markets", min: "staff" },
      { href: "/settings/domains", chatPage: "domains", label: "nav.domains", min: "staff" },
      {
        href: "/settings/checkout-origins",
        chatPage: "checkout_origins",
        label: "nav.checkoutOrigins",
        min: "admin",
      },
      {
        href: "/settings/customer-sign-in",
        chatPage: "customer_sign_in",
        label: "nav.customerSignIn",
        min: "staff",
      },
      { href: "/content/legal", chatPage: "legal", label: "content.legal", min: "staff" },
      { href: "/billing", chatPage: "billing", label: "billing.title", min: "owner" },
    ],
  },
  {
    id: "payments",
    area: "settings",
    icon: "credit-card",
    label: "nav.topics.payments",
    description: "nav.topics.paymentsDesc",
    pages: [
      {
        href: "/settings/payments",
        chatPage: "payment_methods",
        label: "payments.title",
        min: "staff",
      },
      { href: "/settings/tax", chatPage: "tax", label: "nav.taxProfile", min: "staff" },
    ],
  },
  {
    id: "shipping",
    area: "settings",
    icon: "package",
    label: "shipping.title",
    description: "nav.topics.shippingDesc",
    pages: [
      {
        href: "/settings/shipping",
        chatPage: "shipping_methods",
        label: "nav.shippingMethods",
        min: "staff",
      },
      {
        href: "/settings/modules",
        chatPage: "carriers",
        label: "modules.title",
        min: "staff",
      },
    ],
  },
  {
    id: "emails",
    area: "settings",
    icon: "mail",
    label: "nav.emails",
    description: "nav.topics.emailsDesc",
    pages: [
      { href: "/settings/emails", chatPage: "emails", label: "emails.log", min: "admin" },
      {
        href: "/settings/email-branding",
        chatPage: "email_branding",
        label: "nav.emailBranding",
        min: "staff",
      },
      {
        href: "/settings/staff-emails",
        chatPage: "staff_emails",
        label: "nav.staffEmails",
        min: "staff",
      },
    ],
  },
  {
    id: "team",
    area: "settings",
    icon: "users",
    label: "nav.topics.team",
    description: "nav.topics.teamDesc",
    pages: [
      { href: "/staff", chatPage: "staff", label: "nav.staff", min: "admin" },
      { href: "/audit-log", chatPage: "audit_log", label: "nav.auditLog", min: "admin" },
      { href: "/data/privacy", chatPage: "privacy", label: "data.privacy", min: "admin" },
    ],
  },
  {
    id: "integrations",
    area: "settings",
    icon: "connected",
    label: "nav.topics.integrations",
    description: "nav.topics.integrationsDesc",
    pages: [
      { href: "/feeds", chatPage: "feeds", label: "content.feeds", min: "staff" },
      {
        href: "/settings/ad-tracking",
        chatPage: "ad_tracking",
        label: "nav.adTracking",
        min: "admin",
      },
      { href: "/settings/ecomail", chatPage: "ecomail", label: "nav.ecomail", min: "staff" },
      { href: "/settings/heureka", chatPage: "heureka", label: "nav.heureka", min: "admin" },
      { href: "/settings/webhooks", chatPage: "webhooks", label: "nav.webhooks", min: "admin" },
      {
        href: "/settings/developers",
        chatPage: "developers",
        label: "nav.developers",
        min: "admin",
      },
    ],
  },
  {
    id: "import",
    area: "settings",
    icon: "import",
    label: "nav.topics.import",
    description: "nav.topics.importDesc",
    pages: [
      {
        href: "/move",
        chatPage: "shop_move",
        label: "move.nav",
        min: "admin",
        hint: "move.navHint",
      },
      {
        href: "/imports",
        chatPage: "shop_import",
        label: "nav.shopImport",
        min: "admin",
        hint: "nav.shopImportHint",
      },
      {
        href: "/data/imports",
        chatPage: "data_import",
        label: "data.imports",
        min: "admin",
        hint: "nav.csvImportHint",
      },
    ],
  },
  {
    id: "assistant",
    area: "settings",
    icon: "flow-ai",
    label: "nav.topics.assistant",
    description: "nav.topics.assistantDesc",
    pages: [{ href: "/settings/ai", chatPage: "ai_settings", label: "nav.aiUsage", min: "staff" }],
  },
];

const entries: { area: NavArea; section?: NavSection; page: NavPage }[] = [
  { area: "settings", page: settingsOverview },
  { area: "shop", page: accountSecurity },
  ...sections.flatMap((section) =>
    section.pages.map((page) => ({ area: section.area, section, page })),
  ),
];

export function locate(path: string): { area: NavArea; section?: NavSection; page?: NavPage } {
  return (
    entries
      .filter(({ page }) => path === page.href || path.startsWith(`${page.href}/`))
      .sort((a, b) => b.page.href.length - a.page.href.length)[0] ?? { area: "shop" }
  );
}

const opens = (page: NavPage, access: Access) =>
  page.superadmin
    ? access.superadmin
    : hasRole(access.role, page.min) && (!page.searchConsole || access.searchConsole === true);

export function canOpen(path: string, access: Access): boolean {
  const { page } = locate(path);
  return page !== undefined && opens(page, access);
}

export function visibleSections<A extends NavArea>(
  area: A,
  access: Access,
): Extract<NavSection, { area: A }>[] {
  return sections
    .filter((s): s is Extract<NavSection, { area: A }> => s.area === area)
    .flatMap((s) => {
      const [first, ...rest] = s.pages.filter((p) => opens(p, access));
      return first ? [{ ...s, pages: [first, ...rest] as const }] : [];
    });
}

declare const PAGE_NAMES: Record<TextKey, readonly string[]>;
const fold = (text: string) => text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
const foldedNames = (key: TextKey) => PAGE_NAMES[key].map(fold);

export function findPages(
  query: string,
  access: Access,
): { page: NavPage; section?: NavSection }[] {
  const q = fold(query.trim());
  if (!q) return [];
  const all: { page: NavPage; section?: NavSection }[] = [
    ...visibleSections("shop", access),
    ...visibleSections("settings", access),
  ].flatMap((section) => section.pages.map((page) => ({ page, section })));
  for (const page of [settingsOverview, accountSecurity])
    if (hasRole(access.role, page.min)) all.push({ page });
  const rank = ({ page, section }: (typeof all)[number]) => {
    const names = foldedNames(page.label);
    if (names.some((name) => name.startsWith(q))) return 0;
    if (names.some((name) => name.includes(q))) return 1;
    return section && foldedNames(section.label).some((name) => name.includes(q)) ? 2 : 3;
  };
  return all
    .map((hit) => ({ hit, rank: rank(hit) }))
    .filter((r) => r.rank < 3)
    .sort((a, b) => a.rank - b.rank)
    .map((r) => r.hit);
}
