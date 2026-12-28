import type { Schemas } from "./api.ts";

export type FeedSource = Exclude<Schemas["Source"], "store">;

export function shopUrl(raw: string): string {
  const v = raw.trim();
  return v.includes("://") ? v : `https://${v}`;
}

export function feedImporterHref(feed: Schemas["FeedHint"]): string {
  return `/imports?${new URLSearchParams({ source: feed.source, feed: feed.url })}`;
}

export function feedPrefill(search: string): { source: FeedSource; url: string } | undefined {
  const params = new URLSearchParams(search);
  const url = params.get("feed");
  if (!url) return undefined;
  return { source: params.get("source") === "google" ? "google" : "heureka", url };
}

export function waitingImport<R extends Pick<Schemas["ImportRun"], "status">>(
  newestFirst: readonly R[],
): R | undefined {
  return newestFirst.find((run) => run.status === "analyzed");
}

/** Products only: one product groups several items of the source (its variants). */
export function productCounts({
  status,
  report,
  progress,
}: Pick<Schemas["ImportRun"], "status" | "report" | "progress">) {
  if (status === "applied" || (status === "failed" && progress.total > 0)) {
    const { total: found, created, updated } = progress;
    return { found, created, updated, rest: found - created - updated };
  }
  return (
    report && {
      found: report.products,
      created: report.new_products,
      updated: report.updated_products,
      rest: 0,
    }
  );
}

export type BrandAction = "apply" | "in_use";

export function nameAction(
  suggested: string | null | undefined,
  current: string | undefined,
): BrandAction | undefined {
  if (!suggested) return undefined;
  return suggested === current ? "in_use" : "apply";
}

export function logoAction(
  asset: Pick<Schemas["Asset"], "id" | "status">,
  brand: Pick<Schemas["Brand"], "logo_asset_id" | "logo_in_shop"> | undefined,
): BrandAction | "processing" | "failed" {
  if (brand?.logo_in_shop && asset.id === brand.logo_asset_id) return "in_use";
  if (asset.status === "ready") return "apply";
  return asset.status === "failed" ? "failed" : "processing";
}
