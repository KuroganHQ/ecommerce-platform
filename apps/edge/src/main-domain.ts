import { type Site, splitLocale } from "./sites.ts";

/**
 * `no-store`: browsers keep a cached 301 for ever, and two of them would loop after the shop
 * changes its main domain back.
 */
export async function mainDomainRedirect(
  site: Pick<Site, "locale" | "locales" | "redirect_host" | "preview">,
  method: string,
  url: URL,
  resolve: (host: string) => Promise<Pick<Site, "redirect_host"> | null>,
): Promise<Response | null> {
  if (!site.redirect_host || site.preview) return null;
  const path = splitLocale(site, url.pathname)?.path ?? url.pathname;
  if ((method !== "GET" && method !== "HEAD") || path.startsWith("/_")) return null;
  const main = await resolve(site.redirect_host).catch(() => null);
  if (!main || main.redirect_host) return null;
  const to = new URL(url);
  to.hostname = site.redirect_host;
  return new Response(null, {
    status: 301,
    headers: { location: to.href, "cache-control": "no-store" },
  });
}
