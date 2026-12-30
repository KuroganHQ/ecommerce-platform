import { createQuery } from "@tanstack/solid-query";
import { errorMessage, t } from "../i18n/index.ts";
import { ApiError, api, type Schemas, tenantHeader, unwrap } from "./api.ts";
import { tenantKey } from "./me.ts";
import { CONTENT_LOCALES } from "./product-form.ts";

export function contentError(error: unknown): string {
  return error instanceof ApiError && error.detail ? error.detail : errorMessage(error);
}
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
/** Fetch all pages for menu targets and lists; follow cursors rather than dropping legal pages. */
export function useContentPages() {
  return createQuery(() => ({
    queryKey: tenantKey("content-pages"),
    queryFn: async () => {
      const header = tenantHeader();
      const items: Schemas["PageSummary"][] = [];
      let home: Schemas["HomeSummary"] | undefined;
      let cursor: string | undefined;
      do {
        const page = await unwrap(
          api.GET("/admin/v1/pages", { params: { header, query: { cursor, limit: 100 } } }),
        );
        items.push(...page.items);
        home = page.home;
        if (page.next_cursor && page.next_cursor === cursor)
          throw new Error("Repeated page cursor");
        cursor = page.next_cursor ?? undefined;
      } while (cursor);
      return { home, items };
    },
  }));
}

export const pageQuery = (id: string | undefined) => ({
  queryKey: tenantKey("content-page", id),
  enabled: !!id,
  queryFn: () =>
    unwrap(
      api.GET("/admin/v1/pages/{id}", {
        params: { header: tenantHeader(), path: { id: id ?? "" } },
      }),
    ),
});
