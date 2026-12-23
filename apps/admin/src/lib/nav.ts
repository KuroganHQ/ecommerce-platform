import type { IconName } from "@platform/ui";
import { flatten } from "@solid-primitives/i18n";
import { cs } from "../i18n/cs.ts";
import { en } from "../i18n/en.ts";
import type { TextKey } from "../i18n/index.ts";
import { sk } from "../i18n/sk.ts";
import { hasRole, type Role } from "./api.ts";

export type NavArea = "shop" | "settings";

export interface NavPage {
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
  href: "/settings",
  label: "nav.allSettings",
  min: "staff",
};

const accountSecurity: NavPage = {
  href: "/account/security",
  label: "nav.security",
  min: "staff",
};

export const sections: readonly NavSection[] = [
  {
    id: "home",
    area: "shop",
    icon: "home",
    label: "nav.home",
    pages: [{ href: "/", label: "nav.home", min: "staff" }],
  },
  {
    id: "orders",
    area: "shop",
    icon: "list-task",
    label: "orders.title",
    pages: [
      { href: "/orders", label: "nav.allOrders", min: "staff" },
      { href: "/withdrawals", label: "fulfillment.withdrawals", min: "staff" },
      { href: "/payments/exceptions", label: "nav.exceptions", min: "staff" },
      { href: "/payments/bank", label: "nav.bank", min: "staff" },
      { href: "/data/archived-orders", label: "nav.archive", min: "staff" },
    ],
  },
  {
    id: "products",
    area: "shop",
    icon: "package",
    label: "nav.products",
    pages: [
      { href: "/products", label: "nav.allProducts", min: "staff" },
      { href: "/categories", label: "nav.categories", min: "staff" },
      { href: "/collections", label: "nav.collections", min: "staff" },
      { href: "/inventory", label: "nav.inventory", min: "staff" },
      { href: "/parameters", label: "nav.parameters", min: "staff" },
      { href: "/ai/bulk-edit", label: "nav.aiBulk", min: "staff" },
    ],
  },
  {
    id: "customers",
    area: "shop",
    icon: "user",
    label: "customers.title",
    pages: [
      { href: "/customers", label: "nav.allCustomers", min: "staff" },
      { href: "/marketing/segments", label: "nav.segments", min: "staff" },
      { href: "/marketing/subscribers", label: "nav.subscribers", min: "staff" },
    ],
  },
  {
    id: "marketing",
    area: "shop",
    icon: "bullhorn",
    label: "nav.marketing",
    pages: [
      { href: "/marketing/campaigns", label: "nav.campaigns", min: "staff" },
      { href: "/marketing/flows", label: "nav.flows", min: "staff" },
      { href: "/marketing/reviews", label: "nav.reviews", min: "staff" },
    ],
  },
  {
    id: "discounts",
    area: "shop",
    icon: "tag",
    label: "nav.discounts",
    pages: [
      { href: "/sales", label: "sales.title", min: "staff" },
      { href: "/coupons", label: "nav.coupons", min: "staff" },
      { href: "/price-lists", label: "nav.priceLists", min: "staff" },
    ],
  },
  {
    id: "store",
    area: "shop",
    icon: "template",
    label: "nav.onlineStore",
    pages: [
      { href: "/themes", label: "nav.themes", min: "staff" },
      { href: "/content/pages", label: "content.pages", min: "staff" },
      { href: "/content/blog", label: "content.blog", min: "staff" },
      { href: "/content/menus", label: "content.menus", min: "staff" },
      { href: "/content/redirects", label: "redirects.title", min: "staff" },
      { href: "/settings/search", label: "content.search", min: "staff" },
      {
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
      { href: "/analytics", label: "dashboard.title", min: "staff" },
      { href: "/insights", label: "nav.insights", min: "staff" },
      { href: "/experiments", label: "nav.experiments", min: "admin" },
    ],
  },
  {
    id: "platform",
    area: "shop",
    icon: "admin",
    label: "nav.platform",
    pages: [{ href: "/platform/jobs", label: "nav.jobs", min: "staff", superadmin: true }],
  },
  {
    id: "shop",
    area: "settings",
    icon: "building",
    label: "nav.topics.shop",
    description: "nav.topics.shopDesc",
    pages: [
      { href: "/markets", label: "nav.markets", min: "staff" },
      {
        href: "/settings/checkout-origins",
        label: "nav.checkoutOrigins",
        min: "admin",
      },
      { href: "/content/legal", label: "content.legal", min: "staff" },
    ],
  },
  {
    id: "payments",
    area: "settings",
    icon: "credit-card",
    label: "nav.topics.payments",
    description: "nav.topics.paymentsDesc",
    pages: [
      { href: "/settings/payments", label: "payments.title", min: "staff" },
      { href: "/settings/tax", label: "nav.taxProfile", min: "staff" },
    ],
  },
  {
    id: "shipping",
    area: "settings",
    icon: "package",
    label: "shipping.title",
    description: "nav.topics.shippingDesc",
    pages: [
      { href: "/settings/shipping", label: "nav.shippingMethods", min: "staff" },
      { href: "/settings/carriers", label: "fulfillment.carriers", min: "admin" },
    ],
  },
  {
    id: "emails",
    area: "settings",
    icon: "mail",
    label: "nav.emails",
    description: "nav.topics.emailsDesc",
    pages: [
      { href: "/settings/emails", label: "emails.log", min: "admin" },
      {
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
      { href: "/staff", label: "nav.staff", min: "admin" },
      { href: "/audit-log", label: "nav.auditLog", min: "admin" },
      { href: "/data/privacy", label: "data.privacy", min: "admin" },
    ],
  },
  {
    id: "integrations",
    area: "settings",
    icon: "connected",
    label: "nav.topics.integrations",
    description: "nav.topics.integrationsDesc",
    pages: [
      { href: "/feeds", label: "content.feeds", min: "staff" },
      { href: "/settings/ad-tracking", label: "nav.adTracking", min: "admin" },
      { href: "/settings/webhooks", label: "nav.webhooks", min: "admin" },
    ],
  },
  {
    id: "import",
    area: "settings",
    icon: "import",
    label: "nav.topics.import",
    description: "nav.topics.importDesc",
    pages: [
      { href: "/imports", label: "nav.shopImport", min: "admin" },
      { href: "/data/imports", label: "data.imports", min: "admin" },
    ],
  },
  {
    id: "assistant",
    area: "settings",
    icon: "flow-ai",
    label: "nav.topics.assistant",
    description: "nav.topics.assistantDesc",
    pages: [{ href: "/settings/ai", label: "nav.aiUsage", min: "staff" }],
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

const opens = (page: NavPage, access: Access) =>
  page.superadmin ? access.superadmin : hasRole(access.role, page.min);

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

const dictionaries = [cs, sk, en].map((d) => flatten(d));
const fold = (text: string) => text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
const foldedNames = (key: TextKey) => dictionaries.map((d) => fold(d[key]));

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
