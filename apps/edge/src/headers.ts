/**
 * Header hygiene and security headers (spec §9.3.6, A2, A26).
 */

/** Routing/identity headers a client must never be able to supply (spec A2). */
const UNTRUSTED =
  /^(x-tenant|x-market|x-locale|x-storefront-.*|x-forwarded-.*|forwarded|x-real-ip|x-platform-.*|x-cart-token|x-customer-session|x-google-browser|x-consent-.*|x-client-ip|x-client-user-agent|x-experiment|x-preview-token|x-shop-origin|x-theme-artifact|x-session-.*|x-e2e-rate-key|cf-connecting-ip|true-client-ip)$/i;

export function stripUntrusted(headers: Headers): Headers {
  const out = new Headers();
  for (const [k, v] of headers) if (!UNTRUSTED.test(k)) out.append(k, v);
  return out;
}

/**
 * The only request headers a worker sees (besides the platform context id). Nothing comes from
 * the client: theme HTML is cached per (tenant, market, locale, path), so any client header the
 * output could vary on (Accept, Accept-Language, User-Agent, cookies) would poison that cache.
 */
export function workerRequestHeaders(): Headers {
  return new Headers({ accept: "text/html" });
}

// Hop-by-hop headers, Miniflare internals and anything that would let a worker set state.
const RESPONSE_DROP =
  /^(connection|keep-alive|transfer-encoding|upgrade|te|trailer|proxy-.*|mf-.*|set-cookie|content-security-policy.*|x-powered-by|content-length|content-encoding)$/i;

/** Copies worker response headers the edge is willing to forward. */
export function workerResponseHeaders(from: Headers): Headers {
  const out = new Headers();
  for (const [k, v] of from) if (!RESPONSE_DROP.test(k)) out.append(k, v);
  return out;
}

export type CspProfile = "theme" | "checkout" | "account";

/**
 * Edge-owned CSP (spec §12.3 safety, A26). `scriptHashes` are the hashes of the unavoidable
 * inline scripts (Astro's island bootstrap), computed from the pinned Astro version at pack time.
 */
export function contentSecurityPolicy(
  profile: CspProfile,
  opts: {
    scriptHashes: string[];
    styleHashes: string[];
    checkoutOrigin?: string;
    /** Origin of the pickup-point widget (checkout only): Packeta's or the local mock. */
    widgetOrigin?: string;
    /**
     * Stripe.js and the Payment Element (checkout only): allowed only on the pages that can
     * pay (the checkout and the order page), never on account pages (WP11).
     */
    stripe?: boolean;
    formOrigin?: string;
    /** Who may frame the page (theme previews: the admin origin, A21); default nobody. */
    frameAncestors?: string;
  },
): string {
  const hashes = (h: string[]) => h.map((x) => ` '${x}'`).join("");
  const common = [
    "default-src 'self'",
    `script-src 'self'${hashes(opts.scriptHashes)}`,
    `style-src 'self'${hashes(opts.styleHashes)}`,
    // Attribute styles cannot fetch anything beyond img-src; needed for component style props.
    "style-src-attr 'unsafe-inline'",
    "img-src 'self' data:",
    "font-src 'self'",
    "object-src 'none'",
    "worker-src 'none'",
    "base-uri 'self'",
    `frame-ancestors ${opts.frameAncestors ?? "'none'"}`,
  ];
  if (profile === "theme") {
    return [
      ...common,
      "connect-src 'self'",
      "frame-src 'none'",
      // The checkout handoff is a same-origin POST that redirects to the checkout origin.
      `form-action 'self'${opts.checkoutOrigin ? ` ${opts.checkoutOrigin}` : ""}`,
    ].join("; ");
  }
  if (profile === "account")
    return [...common, "connect-src 'self'", "frame-src 'none'", "form-action 'self'"].join("; ");
  const widget = opts.widgetOrigin ?? "https://widget.packeta.com";
  const stripeScript = opts.stripe ? " https://js.stripe.com https://*.js.stripe.com" : "";
  return [
    ...common.map((d) => (d.startsWith("script-src") ? `${d}${stripeScript} ${widget}` : d)),
    `connect-src 'self'${opts.stripe ? " https://api.stripe.com" : ""}`,
    // Pickup-point widget and Stripe Payment Element (spec §9.4), loaded on interaction only.
    `frame-src${opts.stripe ? " https://js.stripe.com https://*.js.stripe.com https://hooks.stripe.com" : ""} ${widget}`,
    `form-action 'self'${opts.formOrigin ? ` ${opts.formOrigin}` : ""}`,
  ].join("; ");
}

const PLATFORM_FALLBACK_CSP =
  "default-src 'none'; frame-ancestors 'none'; worker-src 'none'; base-uri 'none'; form-action 'none'";

/** `strict-origin`, not `no-referrer`, keeps the page's own form POSTs from sending `Origin: null`. */
export const PLATFORM_REFERRER_POLICY = "strict-origin";

export function platformPageHeaders(csp: string | null, pays = false): Record<string, string> {
  return {
    ...securityHeaders("checkout", csp ?? PLATFORM_FALLBACK_CSP, pays),
    "cache-control": "no-store",
    "referrer-policy": PLATFORM_REFERRER_POLICY,
    "x-frame-options": "DENY",
  };
}

/** `pays`: the page mounts the payment field, whose Google Pay window needs its opener. */
export function securityHeaders(
  profile: CspProfile,
  csp: string,
  pays = false,
): Record<string, string> {
  const stripe = 'self "https://js.stripe.com"';
  const payment =
    profile !== "checkout" ? "" : pays ? `${stripe} "https://*.js.stripe.com"` : stripe;
  return {
    "content-security-policy": csp,
    "referrer-policy": "strict-origin-when-cross-origin",
    "x-content-type-options": "nosniff",
    "cross-origin-opener-policy":
      profile === "theme" || pays ? "same-origin-allow-popups" : "same-origin",
    "permissions-policy": `camera=(), microphone=(), geolocation=(), usb=(), payment=(${payment})`,
  };
}
