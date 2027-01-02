/** Shared tenant-scoped queries used by several screens. */
import { createQuery } from "@tanstack/solid-query";
import { api, queryClient, type Schemas, tenantHeader, unwrap } from "./api.ts";
import { type CategoryNode, categoryName, flatten } from "./category-tree.ts";
import { tenantKey } from "./me.ts";
import { PENDING, RUN_ACTIVE } from "./themes.ts";

export function useCategoryTree() {
  return createQuery(() => ({
    queryKey: tenantKey("categories"),
    queryFn: () => unwrap(api.GET("/admin/v1/categories", { params: { header: tenantHeader() } })),
  }));
}

/**
 * Every parameter definition (all pages): the product editor needs the full set to edit the
 * values it already has. ponytail: bounded at 5 000 definitions; add server-side search if
 * tenants get near that.
 */
export function useParameters() {
  return createQuery(() => ({
    queryKey: tenantKey("parameters"),
    queryFn: async () => {
      const header = tenantHeader();
      const items: Schemas["ParameterRow"][] = [];
      let cursor: string | undefined;
      let truncated = false;
      for (let page = 0; page < 50; page++) {
        const res = await unwrap(
          api.GET("/admin/v1/parameters", { params: { header, query: { limit: 100, cursor } } }),
        );
        items.push(...res.items);
        cursor = res.next_cursor ?? undefined;
        if (!cursor) break;
        truncated = page === 49;
      }
      return { items, truncated };
    },
  }));
}

export function useTaxCategories() {
  return createQuery(() => ({
    queryKey: ["tax-categories"],
    queryFn: () =>
      unwrap(api.GET("/admin/v1/tax-categories", { params: { header: tenantHeader() } })),
    staleTime: 3_600_000,
  }));
}

export function usePriceLists() {
  return createQuery(() => ({
    queryKey: tenantKey("price-lists"),
    queryFn: () => unwrap(api.GET("/admin/v1/price-lists", { params: { header: tenantHeader() } })),
  }));
}

export function useShippingMethods(marketId: string) {
  return createQuery(() => ({
    queryKey: tenantKey("shipping-methods", marketId),
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/shipping-methods", {
          params: { header: tenantHeader(), query: { market_id: marketId } },
        }),
      ),
  }));
}

export function useMarkets() {
  return createQuery(() => ({
    queryKey: tenantKey("markets"),
    queryFn: () => unwrap(api.GET("/admin/v1/markets", { params: { header: tenantHeader() } })),
  }));
}

/** The market a shop starts with: its country and language are the defaults of forms. */
export function useHomeMarket() {
  const markets = useMarkets();
  return {
    settled: () => !markets.isPending,
    market: () => markets.data?.items.find((m) => m.is_default),
  };
}

export function useBrands() {
  return createQuery(() => ({
    queryKey: tenantKey("products", "brands"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/products/brands", { params: { header: tenantHeader() } })),
  }));
}

export function useTodo(
  options: {
    refetchOnMount?: "always";
    refetchOnWindowFocus?: (q: { state: { data?: Schemas["Todo"] } }) => "always" | false;
  } = {},
) {
  return createQuery(() => ({
    ...options,
    queryKey: tenantKey("todo"),
    queryFn: () => unwrap(api.GET("/admin/v1/todo", { params: { header: tenantHeader() } })),
  }));
}

const waitingWork =
  /^\/admin\/v1\/(orders|refunds|withdrawals|reviews|bank-accounts|bank-transactions|products|inventory)\b(?!.*\/(preview|export)$)/;

const movesStock = /^\/admin\/v1\/(orders|withdrawals|bank-accounts|bank-transactions)\b/;

api.use({
  onResponse({ request, response, schemaPath }) {
    if (!response.ok || request.method === "GET" || !waitingWork.test(schemaPath)) return;
    const outdated = movesStock.test(schemaPath) ? ["todo", "products", "inventory"] : ["todo"];
    for (const key of outdated) void queryClient.invalidateQueries({ queryKey: tenantKey(key) });
  },
});

api.use({
  onResponse({ request, response, schemaPath }) {
    if (!response.ok || request.method === "GET") return;
    if (/^\/admin\/v1\/pages\b/.test(schemaPath))
      void queryClient.invalidateQueries({ queryKey: tenantKey("go-live") });
    if (schemaPath === "/admin/v1/legal/publish")
      queryClient.removeQueries({ queryKey: tenantKey("content-page") });
  },
});

const POLL_MS = 3000;
const PICTURES_FRESH_MS = 4 * 60_000;

export function useThemeVersions() {
  return createQuery(() => ({
    queryKey: tenantKey("theme-revisions"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/themes/revisions", { params: { header: tenantHeader() } })),
    refetchInterval: (q: { state: { data?: Schemas["RevisionList"] } }) =>
      q.state.data?.items.some((r) => PENDING.has(r.status)) ? POLL_MS : false,
  }));
}

export function useThemePresets(live: () => string | undefined) {
  return createQuery(() => ({
    queryKey: tenantKey("theme-presets", live()),
    enabled: Boolean(live()),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/themes/presets", { params: { header: tenantHeader() } })),
    staleTime: PICTURES_FRESH_MS,
  }));
}

export function useThemeVersion(id: () => string | undefined) {
  return createQuery(() => ({
    queryKey: tenantKey("theme-revision", id(), "tokens"),
    enabled: Boolean(id()),
    staleTime: 0,
    queryFn: () =>
      unwrap(
        api.GET("/admin/v1/themes/revisions/{id}", {
          params: { header: tenantHeader(), path: { id: id() ?? "" } },
        }),
      ),
  }));
}

export function useLook(enabled: () => boolean = () => true) {
  return createQuery(() => ({
    queryKey: tenantKey("look"),
    enabled: enabled(),
    queryFn: () => unwrap(api.GET("/admin/v1/themes/look", { params: { header: tenantHeader() } })),
    refetchOnWindowFocus: "always" as const,
  }));
}

export function useThemeAiRuns() {
  return createQuery(() => ({
    queryKey: tenantKey("theme-ai-runs"),
    queryFn: () =>
      unwrap(api.GET("/admin/v1/themes/ai-runs", { params: { header: tenantHeader() } })),
    refetchInterval: (q: { state: { data?: Schemas["AiThemeRunList"] } }) =>
      q.state.data?.items.some((r) => RUN_ACTIVE.has(r.status)) ? POLL_MS : false,
  }));
}

export function useCollections() {
  return createQuery(() => ({
    queryKey: tenantKey("collections"),
    queryFn: () => unwrap(api.GET("/admin/v1/collections", { params: { header: tenantHeader() } })),
  }));
}

/** Campaign recipient segments (WP18). */
export function useSegments() {
  return createQuery(() => ({
    queryKey: tenantKey("segments"),
    queryFn: () => unwrap(api.GET("/admin/v1/segments", { params: { header: tenantHeader() } })),
  }));
}

export function useAudience(rules: () => Schemas["Rules"], enabled: () => boolean = () => true) {
  return createQuery(() => ({
    queryKey: tenantKey("audience", rules()),
    queryFn: () =>
      unwrap(
        api.POST("/admin/v1/segments/preview", {
          params: { header: tenantHeader() },
          body: rules(),
        }),
      ),
    enabled: enabled(),
    staleTime: 0,
  }));
}

/** Indented options for selecting a category ("Clothing / T-shirts" depth shown with dashes). */
export function categoryOptions(
  tree: readonly CategoryNode[],
  locales: readonly string[],
  exclude: ReadonlySet<string> = new Set(),
): { value: string; label: string }[] {
  return flatten(tree)
    .filter((r) => !exclude.has(r.node.id))
    .map((r) => ({
      value: r.node.id,
      label: `${"— ".repeat(r.depth)}${categoryName(r.node, locales)}`,
    }));
}
