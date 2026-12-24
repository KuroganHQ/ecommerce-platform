/**
 * A page read on another domain of the market goes to its main domain (`redirect_host`, set by the
 * API only while the main domain works). `no-store`: browsers keep a cached 301 for ever, and two
 * of them would loop after the shop changes its main domain back.
 */
export function mainDomainRedirect(
  site: { redirect_host?: string | undefined; preview?: unknown },
  method: string,
  url: URL,
): Response | null {
  if (!site.redirect_host || site.preview) return null;
  if ((method !== "GET" && method !== "HEAD") || url.pathname.startsWith("/_")) return null;
  const to = new URL(url);
  to.hostname = site.redirect_host;
  return new Response(null, {
    status: 301,
    headers: { location: to.href, "cache-control": "no-store" },
  });
}
