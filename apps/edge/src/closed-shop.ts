import { createHash } from "node:crypto";
import { securityHeaders } from "./headers.ts";
import { accountOrigin } from "./identify.ts";
import type { Site } from "./sites.ts";

/** `commerce::closing::ClosedShop`. */
export interface ClosedShop {
  name: string;
  seller: {
    company_name: string;
    company_id: string;
    street: string;
    city: string;
    postal_code: string;
    country: string;
    email: string;
    phone: string;
    registry: string;
  };
  legal_pages: { legal_type: string; locale: string; slug: string; title: string }[];
}

const OPEN = [
  /^\/o(\/|$)/,
  /^\/payment-return$/,
  /^\/withdraw(\/|$)/,
  /^\/(review|consent|newsletter|watch|flows)(\/|$)/,
  /^\/_p\/(orders|fake-pay|withdraw|unsubscribe)(\/|$)/,
  /^\/_p\/(consent|reviews|e|tokens\.css)$/,
  /^\/_p\/newsletter\/(confirm|unsubscribe|resubscribe|click)$/,
  /^\/_p\/(watch\/confirm|flows\/unsubscribe|checkout\/place-order)$/,
  /^\/(_astro|_checkout|media)\//,
  /^\/robots\.txt$/,
  /^\/(?!_p\/).+\.(css|m?js|svg|png|jpe?g|gif|webp|avif|ico|woff2?|webmanifest)$/i,
];
const CONTENT_PAGE = /^\/pages\/([^/]+)$/;

export function staysOpen(closed: ClosedShop, pathWithoutLocale: string): boolean {
  const slug = CONTENT_PAGE.exec(pathWithoutLocale)?.[1];
  return slug
    ? closed.legal_pages.some((p) => p.slug === slug)
    : OPEN.some((open) => open.test(pathWithoutLocale));
}

const TEXTS = {
  cs: {
    title: "Obchod je zavřený",
    lead: "Nové objednávky teď nepřijímáme.",
    orders:
      "Už jste u nás objednali? Svou objednávku dál najdete v odkazu z e‑mailu nebo ve svém účtu. Zaplatit ji, odstoupit od smlouvy i reklamovat zboží můžete jako dosud.",
    account: "Můj účet",
    seller: "Prodejce",
    id: "IČO",
    legal: "Podmínky a vaše práva",
  },
  sk: {
    title: "Obchod je zatvorený",
    lead: "Nové objednávky teraz neprijímame.",
    orders:
      "Už ste u nás objednali? Svoju objednávku ďalej nájdete v odkaze z e‑mailu alebo vo svojom účte. Zaplatiť ju, odstúpiť od zmluvy aj reklamovať tovar môžete ako doteraz.",
    account: "Môj účet",
    seller: "Predajca",
    id: "IČO",
    legal: "Podmienky a vaše práva",
  },
  en: {
    title: "This shop is closed",
    lead: "We are not taking new orders now.",
    orders:
      "Have you already ordered from us? You can still open your order from the link in your email or from your account. You can pay for it, withdraw from the contract and make a complaint as before.",
    account: "My account",
    seller: "Seller",
    id: "Company ID",
    legal: "Terms and your rights",
  },
};

const STYLE = `:root{color-scheme:light dark;--bg:#f5f7f9;--card:#fff;--ink:#1b1f2a;--muted:#5c6370;--line:#e1e4e8;--link:#274c8a}
@media (prefers-color-scheme:dark){:root{--bg:#14171d;--card:#1c2028;--ink:#eceef2;--muted:#a5acb8;--line:#2e343f;--link:#a9c4f2}}
*{box-sizing:border-box}
body{margin:0;min-height:100dvh;background:var(--bg);color:var(--ink);font:1rem/1.6 system-ui,sans-serif;overflow-wrap:anywhere}
main{max-width:36rem;margin:0 auto;padding:clamp(2rem,10vh,6rem) 1rem 3rem}
.shop{margin:0 0 .5rem;color:var(--muted);font-weight:600}
h1{margin:0 0 .75rem;font-size:clamp(1.75rem,6vw,2.25rem);line-height:1.2}
h2{margin:0 0 .5rem;font-size:1rem}
p{margin:0 0 1rem;text-wrap:pretty}
.lead{font-size:1.125rem}
section{margin-top:1rem;padding:1.25rem;background:var(--card);border:1px solid var(--line);border-radius:.625rem}
section p{margin-bottom:.25rem}
section>:last-child{margin-bottom:-.5rem}
address:last-child{margin-bottom:0}
address{font-style:normal;color:var(--muted)}
ul{margin:0;padding:0;list-style:none}
a{color:var(--link);text-underline-offset:.2em}
li a,.account{display:inline-block;padding:.625rem 0}
a:focus-visible{outline:2px solid var(--link);outline-offset:2px;border-radius:.25rem}`;

const CSP = [
  "default-src 'none'",
  `style-src 'sha256-${createHash("sha256").update(STYLE).digest("base64")}'`,
  "base-uri 'none'",
  "form-action 'none'",
  "frame-ancestors 'none'",
].join("; ");

const escapeHtml = (s: string) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

function page(site: Site, closed: ClosedShop, locale: string): string {
  const language = (["cs", "sk"] as const).find((l) => l === locale.slice(0, 2)) ?? "en";
  const t = TEXTS[language];
  const s = closed.seller;
  const account = accountOrigin(site);
  const contact = [
    escapeHtml(s.company_name),
    escapeHtml(s.street),
    escapeHtml(`${s.postal_code} ${s.city}`.trim()),
    s.country && new Intl.DisplayNames([language], { type: "region" }).of(s.country),
    s.company_id && `${t.id}: ${escapeHtml(s.company_id)}`,
    escapeHtml(s.registry),
    s.email && `<a href="mailto:${escapeHtml(s.email)}">${escapeHtml(s.email)}</a>`,
    s.phone && `<a href="tel:${escapeHtml(s.phone.replace(/\s/g, ""))}">${escapeHtml(s.phone)}</a>`,
  ].filter(Boolean);
  const prefix = locale === site.locale ? "" : `/${locale}`;
  const legal = [...new Set(closed.legal_pages.map((p) => p.legal_type))].flatMap((type) => {
    const versions = closed.legal_pages.filter((p) => p.legal_type === type);
    const inLocale = (l: string) => versions.find((p) => p.locale === l);
    const shown = inLocale(locale) ?? inLocale(site.locale) ?? versions[0];
    if (!shown) return [];
    const href = `${site.shopOrigin ?? ""}${prefix}/pages/${encodeURIComponent(shown.slug)}`;
    return `<li><a href="${escapeHtml(href)}">${escapeHtml(shown.title)}</a></li>`;
  });
  return `<!doctype html><html lang="${language}"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<title>${t.title} – ${escapeHtml(closed.name)}</title>
<style>${STYLE}</style></head>
<body><main>
<p class="shop">${escapeHtml(closed.name)}</p>
<h1>${t.title}</h1>
<p class="lead">${t.lead}</p>
<section><p>${t.orders}</p>${account ? `<a class="account" href="${escapeHtml(account)}/account">${t.account}</a>` : ""}</section>
${contact.length ? `<section><h2>${t.seller}</h2><address>${contact.join("<br>")}</address></section>` : ""}
${legal.length ? `<section><h2>${t.legal}</h2><ul>${legal.join("")}</ul></section>` : ""}
</main></body></html>`;
}

/**
 * 503 and not 404 or 410: search engines and price comparison sites keep the pages and products of
 * a shop that opens again soon.
 */
export function closedResponse(
  site: Site,
  closed: ClosedShop,
  req: Request,
  path: string,
  locale: string,
): Response {
  const headers = new Headers({
    "cache-control": "no-store",
    "retry-after": "3600",
    "x-robots-tag": "noindex",
  });
  if (path.startsWith("/_p/") && !req.headers.get("accept")?.includes("text/html")) {
    headers.set("content-type", "application/problem+json");
    const code = "shop_closed";
    const detail = "the shop is closed and takes no new orders";
    return Response.json(
      { type: "about:blank", title: code, status: 503, code, detail },
      { status: 503, headers },
    );
  }
  for (const [k, v] of Object.entries(securityHeaders("checkout", CSP))) headers.set(k, v);
  headers.set("referrer-policy", "no-referrer");
  headers.set("content-type", "text/html; charset=utf-8");
  return new Response(req.method === "HEAD" ? null : page(site, closed, locale), {
    status: 503,
    headers,
  });
}
