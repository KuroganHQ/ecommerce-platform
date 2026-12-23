import type { IconName } from "@platform/ui";
import type { TextKey } from "../i18n/index.ts";
import { hasRole, type Role } from "./api.ts";

export type NavArea = "shop" | "settings";

export interface NavPage {
  id: string;
  href: string;
  label: TextKey;
  min: Role;
  /** Platform operators only (`me.is_superadmin`), whatever their shop role. */
  superadmin?: boolean;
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
}

export const settingsOverview: NavPage = {
  id: "settings",
  href: "/settings",
  label: "nav.allSettings",
  min: "staff",
};

export const sections: readonly NavSection[] = [
  {
    id: "home",
    area: "shop",
    icon: "home",
    label: "nav.home",
    pages: [{ id: "home", href: "/", label: "nav.home", min: "staff" }],
  },
  {
    id: "orders",
    area: "shop",
    icon: "list-task",
    label: "orders.title",
    pages: [
      { id: "orders", href: "/orders", label: "nav.allOrders", min: "staff" },
      { id: "withdrawals", href: "/withdrawals", label: "fulfillment.withdrawals", min: "staff" },
      { id: "exceptions", href: "/payments/exceptions", label: "nav.exceptions", min: "staff" },
      { id: "bank", href: "/payments/bank", label: "nav.bank", min: "staff" },
      { id: "archive", href: "/data/archived-orders", label: "nav.archive", min: "staff" },
    ],
  },
  {
    id: "products",
    area: "shop",
    icon: "package",
    label: "nav.products",
    pages: [
      { id: "products", href: "/products", label: "nav.allProducts", min: "staff" },
      { id: "categories", href: "/categories", label: "nav.categories", min: "staff" },
      { id: "collections", href: "/collections", label: "nav.collections", min: "staff" },
      { id: "inventory", href: "/inventory", label: "nav.inventory", min: "staff" },
      { id: "parameters", href: "/parameters", label: "nav.parameters", min: "staff" },
      { id: "ai-bulk-edit", href: "/ai/bulk-edit", label: "nav.aiBulk", min: "staff" },
    ],
  },
  {
    id: "customers",
    area: "shop",
    icon: "user",
    label: "customers.title",
    pages: [
      { id: "customers", href: "/customers", label: "nav.allCustomers", min: "staff" },
      { id: "segments", href: "/marketing/segments", label: "nav.segments", min: "staff" },
      { id: "subscribers", href: "/marketing/subscribers", label: "nav.subscribers", min: "staff" },
    ],
  },
  {
    id: "marketing",
    area: "shop",
    icon: "bullhorn",
    label: "nav.marketing",
    pages: [
      { id: "campaigns", href: "/marketing/campaigns", label: "nav.campaigns", min: "staff" },
      { id: "flows", href: "/marketing/flows", label: "nav.flows", min: "staff" },
      { id: "reviews", href: "/marketing/reviews", label: "nav.reviews", min: "staff" },
    ],
  },
  {
    id: "discounts",
    area: "shop",
    icon: "tag",
    label: "nav.discounts",
    pages: [
      { id: "sales", href: "/sales", label: "nav.sales", min: "staff" },
      { id: "coupons", href: "/coupons", label: "nav.coupons", min: "staff" },
      { id: "price-lists", href: "/price-lists", label: "nav.priceLists", min: "staff" },
    ],
  },
  {
    id: "store",
    area: "shop",
    icon: "template",
    label: "nav.onlineStore",
    pages: [
      { id: "themes", href: "/themes", label: "nav.themes", min: "staff" },
      { id: "pages", href: "/content/pages", label: "content.pages", min: "staff" },
      { id: "blog", href: "/content/blog", label: "content.blog", min: "staff" },
      { id: "menus", href: "/content/menus", label: "content.menus", min: "staff" },
      { id: "redirects", href: "/content/redirects", label: "redirects.title", min: "staff" },
      { id: "synonyms", href: "/settings/search", label: "content.search", min: "staff" },
      {
        id: "recommendations",
        href: "/settings/recommendations",
        label: "nav.recommendations",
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
      { id: "insights", href: "/insights", label: "nav.insights", min: "staff" },
      { id: "experiments", href: "/experiments", label: "nav.experiments", min: "admin" },
    ],
  },
  {
    id: "platform",
    area: "shop",
    icon: "admin",
    label: "nav.platform",
    pages: [
      { id: "jobs", href: "/platform/jobs", label: "nav.jobs", min: "staff", superadmin: true },
    ],
  },
  {
    id: "shop",
    area: "settings",
    icon: "building",
    label: "nav.topics.shop",
    description: "nav.topics.shopDesc",
    pages: [
      { id: "markets", href: "/markets", label: "nav.markets", min: "staff" },
      {
        id: "checkout-origins",
        href: "/settings/checkout-origins",
        label: "nav.checkoutOrigins",
        min: "admin",
      },
      { id: "legal", href: "/content/legal", label: "content.legal", min: "staff" },
    ],
  },
  {
    id: "payments",
    area: "settings",
    icon: "credit-card",
    label: "nav.topics.payments",
    description: "nav.topics.paymentsDesc",
    pages: [
      { id: "payments", href: "/settings/payments", label: "payments.title", min: "staff" },
      { id: "tax", href: "/settings/tax", label: "nav.taxProfile", min: "staff" },
    ],
  },
  {
    id: "shipping",
    area: "settings",
    icon: "package",
    label: "shipping.title",
    description: "nav.topics.shippingDesc",
    pages: [
      { id: "shipping", href: "/settings/shipping", label: "nav.shippingMethods", min: "staff" },
      { id: "carriers", href: "/settings/carriers", label: "fulfillment.carriers", min: "admin" },
    ],
  },
  {
    id: "emails",
    area: "settings",
    icon: "mail",
    label: "nav.emails",
    description: "nav.topics.emailsDesc",
    pages: [
      { id: "emails", href: "/settings/emails", label: "nav.emailTemplates", min: "admin" },
      {
        id: "email-branding",
        href: "/settings/email-branding",
        label: "nav.emailBranding",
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
      { id: "staff", href: "/staff", label: "nav.staff", min: "admin" },
      { id: "audit-log", href: "/audit-log", label: "nav.auditLog", min: "admin" },
      { id: "privacy", href: "/data/privacy", label: "data.privacy", min: "admin" },
    ],
  },
  {
    id: "integrations",
    area: "settings",
    icon: "connected",
    label: "nav.topics.integrations",
    description: "nav.topics.integrationsDesc",
    pages: [
      { id: "feeds", href: "/feeds", label: "content.feeds", min: "staff" },
      { id: "ad-tracking", href: "/settings/ad-tracking", label: "nav.adTracking", min: "admin" },
      { id: "webhooks", href: "/settings/webhooks", label: "nav.webhooks", min: "admin" },
    ],
  },
  {
    id: "import",
    area: "settings",
    icon: "import",
    label: "nav.topics.import",
    description: "nav.topics.importDesc",
    pages: [
      { id: "shop-import", href: "/imports", label: "nav.shopImport", min: "admin" },
      { id: "csv-import", href: "/data/imports", label: "data.imports", min: "admin" },
    ],
  },
  {
    id: "assistant",
    area: "settings",
    icon: "flow-ai",
    label: "nav.topics.assistant",
    description: "nav.topics.assistantDesc",
    pages: [{ id: "ai", href: "/settings/ai", label: "nav.aiUsage", min: "staff" }],
  },
];

const entries: { area: NavArea; section?: NavSection; page: NavPage }[] = [
  { area: "settings", page: settingsOverview },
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

export function visibleSections<A extends NavArea>(
  area: A,
  access: Access,
): Extract<NavSection, { area: A }>[] {
  return sections
    .filter((s): s is Extract<NavSection, { area: A }> => s.area === area)
    .flatMap((s) => {
      const [first, ...rest] = s.pages.filter((p) =>
        p.superadmin ? access.superadmin : hasRole(access.role, p.min),
      );
      return first ? [{ ...s, pages: [first, ...rest] as const }] : [];
    });
}
