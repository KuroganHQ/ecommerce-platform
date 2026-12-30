import type { IconName, Tone } from "@platform/ui";
import { createQuery } from "@tanstack/solid-query";
import { type TextKey, t } from "../i18n/index.ts";
import { api, type Schemas, tenantHeader, unwrap } from "./api.ts";
import { SCOPE_AREAS, type Scope, type ScopeArea } from "./api-keys.ts";
import { mediaUrl } from "./config.ts";
import { tenantKey } from "./me.ts";
import { aboutOf, badges, type Module, nameOf } from "./modules.ts";

export type AppRevision = Schemas["AppRevision"];
export type AppCategory = Schemas["AppCategory"];
export type Catalog = Schemas["AppCatalog"];
type Badge = { tone: Tone; label: string };

export const CATEGORIES = [
  "orders",
  "products",
  "marketing",
  "shipping",
  "payments",
  "accounting",
  "other",
] as const satisfies readonly AppCategory[];

export const CATEGORY_ICONS: Record<AppCategory, IconName> = {
  orders: "list-task",
  products: "package",
  marketing: "bullhorn",
  shipping: "package",
  payments: "credit-card",
  accounting: "banknote",
  other: "apps",
};

export const BUILT_IN_PAGES: Record<Schemas["BuiltInKey"], string> = {
  feeds: "/feeds",
  heureka: "/settings/heureka",
  search_console: "/insights/google",
  ecomail: "/settings/ecomail",
  ga4: "/settings/ad-tracking",
  google_ads: "/settings/ad-tracking",
  meta: "/settings/ad-tracking",
  sklik: "/settings/ad-tracking",
};

/** One card of the catalog, whoever makes what it stands for. */
export interface CatalogEntry {
  key: string;
  href: string;
  name: string;
  about: string;
  category: AppCategory;
  picture?: string;
  builtIn: boolean;
  installed: boolean;
  badges: Badge[];
}

function thirdParty(app: Catalog["apps"][number]): CatalogEntry {
  const state: Badge[] = [];
  if (app.suspended) state.push({ tone: "error", label: t("apps.suspended") });
  else if (app.needs_attention) state.push({ tone: "turn", label: t("apps.needsYou") });
  else if (app.installed) state.push({ tone: "success", label: t("apps.installed") });
  if (!app.listed) state.push({ tone: "neutral", label: t("apps.onlyHere") });
  return {
    key: `app:${app.slug}`,
    href: `/apps/${app.slug}`,
    name: app.name,
    about: app.tagline,
    category: app.category,
    picture: app.icon_key ? mediaUrl(app.icon_key) : undefined,
    builtIn: false,
    installed: app.installed,
    badges: state,
  };
}

export function catalogEntries(
  catalog: Catalog,
  modules: readonly Module[],
  canOpen: (path: string) => boolean,
): CatalogEntry[] {
  const ofModule = (m: Module): CatalogEntry => ({
    key: `module:${m.key}`,
    href: m.fields.length > 0 ? "/settings/modules" : "/settings/payments",
    name: nameOf(m),
    about: aboutOf(m),
    category: m.group === "payment" ? "payments" : "shipping",
    builtIn: true,
    installed: m.enabled,
    badges: m.enabled || m.set_up ? badges(m) : [],
  });
  const ofPlatform = ({ key, on }: Catalog["built_in"][number]): CatalogEntry => ({
    key,
    href: BUILT_IN_PAGES[key],
    name: t(`apps.builtIn.${key}.name`),
    about: t(`apps.builtIn.${key}.about`),
    category: "marketing",
    builtIn: true,
    installed: on,
    badges: on ? [{ tone: "success", label: t("modules.on") }] : [],
  });
  return [
    ...catalog.apps.map(thirdParty),
    ...catalog.built_in.map(ofPlatform),
    ...modules.map(ofModule),
  ].filter((entry) => canOpen(entry.href));
}

const fold = (text: string) => text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

export function findEntries(
  entries: readonly CatalogEntry[],
  query: string,
  category: string,
): CatalogEntry[] {
  const words = fold(query).split(/\s+/).filter(Boolean);
  return entries.filter((entry) => {
    const text = fold(`${entry.name} ${entry.about}`);
    return (category === "" || entry.category === category) && words.every((w) => text.includes(w));
  });
}

export interface Permission {
  text: string;
  personal: boolean;
  /** The shop has not agreed to it yet. */
  isNew: boolean;
}

/** What scopes mean for the person who agrees to them. `write` includes `read`. */
export function permissions(
  scopes: readonly string[],
  agreed?: readonly string[],
): { see: Permission[]; change: Permission[] } {
  const has = (held: readonly string[], area: ScopeArea, level: "read" | "write") =>
    held.includes(`${area}:write` satisfies string) ||
    (level === "read" && held.includes(`${area}:read` satisfies Scope));
  const asked = (level: "read" | "write") =>
    SCOPE_AREAS.filter(({ area }) => has(scopes, area, level)).map(({ area, personal }) => ({
      text: t(`apps.${level === "read" ? "see" : "change"}.${area}` as TextKey),
      personal: personal === true,
      isNew: agreed !== undefined && !has(agreed, area, level),
    }));
  return { see: asked("read"), change: asked("write") };
}

/** The servers that get data of the shop. */
export const hostsOf = (revision: Pick<AppRevision, "install_url" | "webhook_url">): string[] => [
  ...new Set([revision.install_url, revision.webhook_url].map((url) => new URL(url).host)),
];

export const useCatalog = () =>
  createQuery(() => ({
    queryKey: tenantKey("apps"),
    queryFn: () => unwrap(api.GET("/admin/v1/apps", { params: { header: tenantHeader() } })),
  }));

export const useMyApps = (enabled: () => boolean) =>
  createQuery(() => ({
    queryKey: tenantKey("my-apps"),
    queryFn: () => unwrap(api.GET("/admin/v1/my-apps", { params: { header: tenantHeader() } })),
    enabled: enabled(),
  }));

export function developerState(app: Schemas["MyApp"]): Badge {
  if (app.suspended) return { tone: "error", label: t("apps.suspended") };
  if (app.latest.state === "in_review") return { tone: "info", label: t("apps.states.in_review") };
  if (app.latest.state === "returned") return { tone: "turn", label: t("apps.states.returned") };
  if (app.latest.state === "listed") return { tone: "success", label: t("apps.states.listed") };
  return {
    tone: "neutral",
    label: t(app.listed ? "apps.states.changed" : "apps.states.draft"),
  };
}
