import { createQuery } from "@tanstack/solid-query";
import { errorMessage, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "./api.ts";
import { pageState } from "./content-form.ts";
import { tenantKey } from "./me.ts";
import { CONTENT_LOCALES } from "./product-form.ts";

export function contentError(error: unknown): string {
  return error instanceof ApiError && error.detail ? error.detail : errorMessage(error);
}
/** The translated reason of a refusal, or the server's own words when there is none. */
export function refusal(error: unknown): string {
  const text = errorMessage(error);
  return error instanceof ApiError && text === t("errors.generic", { code: error.code })
    ? contentError(error)
    : text;
}
export function firstContent(map: Record<string, string>): string {
  return CONTENT_LOCALES.map((l) => map[l]).find(Boolean) ?? Object.values(map)[0] ?? "—";
}
export function menuName(handle: string): string {
  return handle === "main" || handle === "footer" ? t(`content.${handle}`) : handle;
}
/** Where a published page is in the shop of the default market. */
export function pageShopUrl(
  page: Pick<Schemas["PageSummary"], "kind" | "status" | "published_at" | "slug">,
  markets: Schemas["MarketList"] | undefined,
): string | undefined {
  if (pageState(page) !== "published" || !markets?.shop_url) return undefined;
  const locale = markets.items.find((m) => m.is_default)?.default_locale;
  const slug = (locale && page.slug[locale]) || Object.values(page.slug).find(Boolean);
  const folder = page.kind === "blog_post" ? "blog" : "pages";
  return slug && `${markets.shop_url}/${folder}/${slug}`;
}
/** Fetch all pages for menu targets and lists; follow cursors rather than dropping legal pages. */
export function useContentPages() {
  return createQuery(() => ({
    queryKey: tenantKey("content-pages"),
    queryFn: async () => {
      const header = tenantHeader();
      const items: Schemas["PageSummary"][] = [];
      let cursor: string | undefined;
      do {
        const page = await unwrap(
          api.GET("/admin/v1/pages", { params: { header, query: { cursor, limit: 100 } } }),
        );
        items.push(...page.items);
        if (page.next_cursor && page.next_cursor === cursor)
          throw new Error("Repeated page cursor");
        cursor = page.next_cursor ?? undefined;
      } while (cursor);
      return { items };
    },
  }));
}
