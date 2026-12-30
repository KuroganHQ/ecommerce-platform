//! Storefront page models (spec §8.2, §9, A4): what themes render, built from the catalog,
//! pricing and inventory of one tenant and one market.
//!
//! Every page model carries `seo` and `cache` hints. The edge reads `cache` to decide whether
//! a rendered page may be cached (A2); themes can only lower it. Money is `{amount_minor,
//! currency, formatted}`, formatted for the request locale.
//!
//! The market comes from the edge, the tenant from the storefront token; [`context`] loads the
//! market inside the tenant's transaction, so a market of another tenant is simply not found
//! (RLS) and the request fails with `403 market_mismatch`.

pub mod cards;
pub mod content;
pub mod files;
pub mod home_limits;
pub mod home_sections;
pub mod images;
pub mod listing;
pub mod messages;
pub mod pages;
pub mod product;
pub mod purge;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::Serialize;
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::markets::ReturnsOffer;
use crate::money::{Currency, Locale, Money, MoneyView};
use crate::tenancy::CheckoutMode;

pub use listing::{Listing, ListingQuery, listing};

/// The search engine for listings (WP7): category and search pages use it and fall back to
/// the Postgres [`listing`] when it is degraded (A27: search is not part of core readiness).
#[derive(Clone, Copy)]
pub struct Search<'a> {
    pub meili: &'a crate::search::Meili,
    pub storage: &'a platform::storage::Storage,
}

/// The search scope (WP7) of a storefront context: its market and locale.
pub async fn search_scope(
    tx: &mut TenantTx,
    ctx: &Context,
) -> Result<crate::search::query::Scope, Error> {
    crate::search::query::scope(tx, ctx.market.id, &ctx.locale)
        .await?
        .ok_or(Error::NotFound)
}

/// How public storefront URLs are built (canonicals, hreflang, sitemaps). Never taken from
/// request headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicUrls {
    /// `https` in production, `http` for local `*.localhost`.
    pub scheme: String,
    /// A non-default port, for local development (`8080`).
    pub port: Option<u16>,
    /// The registrable domain of account origins (`ACCOUNT_DOMAIN`, A1).
    pub account_domain: String,
}

impl PublicUrls {
    pub fn base(&self, host: &str) -> String {
        match self.port {
            Some(p) => format!("{}://{host}:{p}", self.scheme),
            None => format!("{}://{host}", self.scheme),
        }
    }
}

impl Default for PublicUrls {
    fn default() -> Self {
        Self {
            scheme: "https".into(),
            port: None,
            account_domain: "accounts.localhost".into(),
        }
    }
}

/// One market of the tenant as seen from the storefront.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketCtx {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub currency: Currency,
    pub default_locale: String,
    pub locales: Vec<String>,
    pub country_codes: Vec<String>,
    pub price_list_id: Option<Uuid>,
    pub is_default: bool,
    pub returns: ReturnsOffer,
    /// `https://shop.example` of the market's primary verified domain, if it has one.
    pub base_url: Option<String>,
}

impl MarketCtx {
    /// `cs-CZ`: the market's default language in its first country (hreflang value).
    pub fn hreflang(&self) -> String {
        self.hreflang_for(&self.default_locale)
    }

    /// hreflang of `locale` in this market (`en-CZ`).
    pub fn hreflang_for(&self, locale: &str) -> String {
        let lang = locale.split('-').next().unwrap_or(locale);
        match self.country_codes.first() {
            Some(c) => format!("{lang}-{c}"),
            None => lang.to_owned(),
        }
    }

    /// The market's locales, the default one first (only non-default locales get a prefix).
    pub fn locales_default_first(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.default_locale.as_str()).chain(
            self.locales
                .iter()
                .map(String::as_str)
                .filter(|l| *l != self.default_locale),
        )
    }
}

/// A shop path in `locale` of a market whose default locale is `default_locale` (spec §9.1):
/// unchanged for the default locale, `/en/c/x` otherwise (`/` becomes `/en`).
pub fn locale_path(default_locale: &str, locale: &str, path: &str) -> String {
    if locale == default_locale {
        path.to_owned()
    } else if path == "/" {
        format!("/{locale}")
    } else {
        format!("/{locale}{path}")
    }
}

/// Everything a page model needs about the request: tenant, market, locale, URLs, time.
#[derive(Debug, Clone)]
pub struct Context {
    pub tenant_id: Uuid,
    pub shop_name: String,
    pub market: MarketCtx,
    /// All markets of the tenant (for hreflang alternates), the default one first.
    pub markets: Vec<MarketCtx>,
    pub locale: String,
    pub base_url: String,
    /// The market's account origin (A1): `<label>.<account domain>`.
    pub account_base: String,
    pub now: DateTime<Utc>,
    /// The exact shop origin the edge served (`X-Shop-Origin`); `None` outside storefront
    /// requests, where checkout capability operations fail closed.
    pub origin: Option<crate::checkout_access::ShopOrigin>,
    /// The artifact that renders the page, as the edge says; `None` = the live theme's.
    pub artifact: Option<String>,
}

/// The checkout origin (A1) of a shop base URL: `http://demo.localhost:8080` →
/// `http://checkout.demo.localhost:8080`.
pub fn checkout_base(shop_base: &str) -> String {
    match shop_base.split_once("://") {
        Some((scheme, rest)) => format!("{scheme}://checkout.{rest}"),
        None => format!("checkout.{shop_base}"),
    }
}

#[derive(Debug, Clone, Copy)]
pub enum PlatformLink<'a> {
    /// The page model's `checkout_url`: the C10 start in same-origin mode, the bare checkout
    /// origin (today's handoff contract) in isolated mode.
    CheckoutEntry,
    Order(&'a str),
    WithdrawalForm,
    Withdrawal(&'a str),
    Review(&'a str),
    Consent,
    NewsletterConfirm(&'a str),
    NewsletterPreferences(Option<&'a str>),
    NewsletterClick,
    CampaignOneClick(&'a str),
    FlowOneClick(&'a str),
    FlowUnsubscribe(&'a str),
    RestoreCart(&'a str),
    OrderAgain(&'a str),
    WatchConfirm(&'a str),
    WatchUnsubscribe(&'a str),
}

/// Where the platform links of one shop origin point: `checkout.<shop>` while it is isolated,
/// the exact origin itself once it is same-origin (decision Routing, C11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformLinks {
    base: String,
    mode: CheckoutMode,
    language: Option<String>,
}

impl PlatformLinks {
    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn href(&self, link: PlatformLink<'_>) -> String {
        let same = self.mode == CheckoutMode::SameOrigin;
        let path = match link {
            PlatformLink::CheckoutEntry if same => "/_p/checkout/start".to_owned(),
            PlatformLink::CheckoutEntry => String::new(),
            PlatformLink::Order(t) => match &self.language {
                Some(language) => format!("/o/{t}?lang={language}"),
                None => format!("/o/{t}"),
            },
            PlatformLink::WithdrawalForm => "/withdraw".to_owned(),
            PlatformLink::Withdrawal(t) => format!("/withdraw?t={t}"),
            PlatformLink::Review(t) => format!("/review?token={t}"),
            PlatformLink::Consent => "/consent".to_owned(),
            PlatformLink::NewsletterConfirm(t) => format!("/newsletter/confirm?token={t}"),
            PlatformLink::NewsletterPreferences(Some(t)) => format!("/newsletter?t={t}"),
            PlatformLink::NewsletterPreferences(None) => "/newsletter".to_owned(),
            PlatformLink::NewsletterClick if same => "/newsletter/click".to_owned(),
            PlatformLink::NewsletterClick => "/_p/newsletter/click".to_owned(),
            PlatformLink::CampaignOneClick(t) | PlatformLink::FlowOneClick(t) if same => {
                format!("/_p/unsubscribe/{t}")
            }
            PlatformLink::CampaignOneClick(t) => format!("/_p/newsletter/unsubscribe?t={t}"),
            PlatformLink::FlowOneClick(t) => format!("/_p/flows/unsubscribe?token={t}"),
            PlatformLink::FlowUnsubscribe(t) => format!("/flows/unsubscribe?token={t}"),
            PlatformLink::RestoreCart(t) => format!("/restore-cart?token={t}"),
            PlatformLink::OrderAgain(t) if same => format!("/_p/order-again?token={t}"),
            PlatformLink::OrderAgain(t) => format!("/order-again?token={t}"),
            PlatformLink::WatchConfirm(t) => format!("/watch/confirm?token={t}"),
            PlatformLink::WatchUnsubscribe(t) => format!("/watch/unsubscribe?token={t}"),
        };
        format!("{}{path}", self.base)
    }
}

/// The platform links of `ctx.origin`: the origin the edge served, or the one a background
/// job's resource was made on. Without one, the market's canonical origin.
pub async fn links(tx: &mut TenantTx, ctx: &Context) -> Result<PlatformLinks, Error> {
    let origin = ctx.origin.as_ref().map_or(
        ctx.base_url.as_str(),
        crate::checkout_access::ShopOrigin::as_str,
    );
    let same_origin = sqlx::query_scalar!(
        r#"SELECT 1 AS "one!" FROM platform.checkout_origins
           WHERE origin = $1 AND tenant_id = $2 AND market_id = $3 AND mode = 'same_origin'"#,
        origin,
        tx.tenant_id(),
        ctx.market.id
    )
    .fetch_optional(&mut **tx)
    .await?
    .is_some();
    let language = (ctx.market.locales.len() > 1).then(|| ctx.locale.clone());
    Ok(if same_origin {
        PlatformLinks {
            base: origin.to_owned(),
            mode: CheckoutMode::SameOrigin,
            language,
        }
    } else {
        PlatformLinks {
            base: checkout_base(&ctx.base_url),
            mode: CheckoutMode::Isolated,
            language,
        }
    })
}

impl Context {
    pub fn account_url(&self, path: &str) -> String {
        format!("{}{path}", self.account_base)
    }

    pub fn fmt_locale(&self) -> Locale {
        Locale::from_tag(&self.locale)
    }

    pub fn money(&self, minor: i64) -> MoneyView {
        Money::new(minor, self.market.currency).view(self.fmt_locale())
    }

    /// Absolute URL of `path` as is: media, files, or hrefs that went through [`Self::path`].
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    /// A shop page path in the request locale (`/c/x` → `/en/c/x` for a non-default locale).
    /// Every page-model href goes through it, so themes never build locale prefixes.
    pub fn path(&self, path: &str) -> String {
        locale_path(&self.market.default_locale, &self.locale, path)
    }

    /// Absolute URL of a shop page in the request locale (canonicals, JSON-LD).
    pub fn page_url(&self, path: &str) -> String {
        self.url(&self.path(path))
    }

    /// `""` for the market's default locale, else `/<locale>`: what themes put in front of
    /// the links they build themselves (`/search`, `/p/<slug>`).
    pub fn base_path(&self) -> String {
        locale_path(&self.market.default_locale, &self.locale, "")
    }

    /// The price list of the market, or `409 market_not_priced` (set up by the merchant).
    pub fn price_list(&self) -> Result<Uuid, Error> {
        self.market.price_list_id.ok_or(Error::Conflict {
            code: "market_not_priced",
            detail: "the market has no price list".into(),
        })
    }

    /// Picks the text for the request locale from an i18n object (`{"cs": "..."}`), falling
    /// back to the market's default locale, then to any translation.
    pub fn text(&self, i18n: &Value) -> Option<String> {
        let obj = i18n.as_object()?;
        [self.locale.as_str(), self.market.default_locale.as_str()]
            .iter()
            .find_map(|l| obj.get(*l))
            .or_else(|| obj.values().next())
            .and_then(Value::as_str)
            .map(str::to_owned)
    }
}

pub(crate) async fn markets(tx: &mut TenantTx, urls: &PublicUrls) -> Result<Vec<MarketCtx>, Error> {
    let rows = sqlx::query!(
        r#"SELECT m.id, m.code, m.name, m.currency, m.default_locale, m.locales, m.country_codes,
                  m.price_list_id, m.is_default, m.returns_days, m.returns_free,
                  (SELECT d.hostname FROM platform.domains d
                   WHERE d.market_id = m.id AND d.verified_at IS NOT NULL
                   ORDER BY d.is_primary DESC, d.hostname LIMIT 1) AS host
           FROM markets m ORDER BY m.is_default DESC, m.code"#
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            Some(MarketCtx {
                id: r.id,
                code: r.code,
                name: r.name,
                currency: Currency::parse(&r.currency)?,
                default_locale: r.default_locale,
                locales: r.locales,
                country_codes: r.country_codes,
                price_list_id: r.price_list_id,
                is_default: r.is_default,
                returns: ReturnsOffer {
                    days: r.returns_days,
                    free: r.returns_free,
                },
                base_url: r.host.map(|h| urls.base(&h)),
            })
        })
        .collect())
}

/// Loads the storefront context for `market_id` of the tenant in `tx`. `locale` is a hint
/// (the edge's market locale); anything the market does not offer falls back to its default.
pub async fn context(
    tx: &mut TenantTx,
    urls: &PublicUrls,
    market_id: Uuid,
    locale: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Context, Error> {
    let markets = markets(tx, urls).await?;
    let market = markets
        .iter()
        .find(|m| m.id == market_id)
        .cloned()
        .ok_or(Error::Forbidden {
            code: "market_mismatch",
        })?;
    // A market without a verified domain is not published: nothing is revealed about it.
    let base_url = market.base_url.clone().ok_or(Error::NotFound)?;
    let tenant = sqlx::query!(
        "SELECT name, slug FROM platform.tenants WHERE id = $1",
        tx.tenant_id()
    )
    .fetch_one(&mut **tx)
    .await?;
    let label = crate::tenancy::account_host_label(&tenant.slug, &market.code, market.is_default);
    let account_base = urls.base(&format!("{label}.{}", urls.account_domain));
    let locale = locale
        .filter(|l| market.locales.iter().any(|m| m == l))
        .unwrap_or(&market.default_locale)
        .to_owned();
    Ok(Context {
        tenant_id: tx.tenant_id(),
        shop_name: tenant.name,
        market,
        markets,
        locale,
        base_url,
        account_base,
        now,
        origin: None,
        artifact: None,
    })
}

// ---------------------------------------------------------------------------------------
// Shapes shared by the page models

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Link {
    pub label: String,
    pub href: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Alternate {
    /// hreflang value (`cs-CZ`, `x-default`).
    pub locale: String,
    pub href: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct Seo {
    pub title: String,
    pub description: String,
    pub canonical: String,
    pub alternates: Vec<Alternate>,
    /// JSON-LD documents for `<script type="application/ld+json">`.
    pub json_ld: Vec<Value>,
    /// `noindex,follow` on filtered listings (spec §9.5); absent otherwise.
    pub robots: Option<String>,
}

/// Cache hints the edge reads from every page model (spec §8.2, A2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CacheHints {
    pub public: bool,
    /// Seconds.
    pub max_age: u32,
    /// Purge tags (`product:<id>`, `category:<id>`, `shop`, ...).
    pub tags: Vec<String>,
    /// From this moment the model is wrong: it must not be served even while a new one is made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<DateTime<Utc>>,
}

impl CacheHints {
    pub fn public(max_age: u32, tags: Vec<String>) -> Self {
        Self {
            public: true,
            max_age,
            tags,
            valid_until: None,
        }
    }

    pub fn until(self, valid_until: Option<DateTime<Utc>>) -> Self {
        Self {
            valid_until,
            ..self
        }
    }

    /// Per-visitor data: never cached anywhere (A2).
    pub fn private() -> Self {
        Self {
            public: false,
            max_age: 0,
            tags: Vec::new(),
            valid_until: None,
        }
    }
}

/// hreflang alternates: the same page in every (market, locale) that has it, plus
/// `x-default` for the default locale of the default market. `path_for` returns the
/// unprefixed path in that market and locale (`/p/<slug in that locale>`).
pub fn alternates(
    ctx: &Context,
    path_for: impl Fn(&MarketCtx, &str) -> Option<String>,
) -> Vec<Alternate> {
    let mut out = Vec::new();
    for m in &ctx.markets {
        let Some(base) = &m.base_url else {
            continue;
        };
        for locale in m.locales_default_first() {
            let Some(path) = path_for(m, locale) else {
                continue;
            };
            let href = format!("{base}{}", locale_path(&m.default_locale, locale, &path));
            out.push(Alternate {
                locale: m.hreflang_for(locale),
                href: href.clone(),
            });
            if m.is_default && locale == m.default_locale {
                out.push(Alternate {
                    locale: "x-default".into(),
                    href,
                });
            }
        }
    }
    // A lone market in one locale has nothing to alternate with.
    if out.len() <= 2 && ctx.markets.len() <= 1 {
        out.clear();
    }
    out
}

/// Plain text of sanitized HTML, cut at `max` characters on a word boundary (meta
/// descriptions).
pub fn plain_excerpt(html: &str, max: usize) -> String {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                text.push(' ');
            }
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text = text
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out = String::new();
    for w in words {
        if out.chars().count() + w.chars().count() + 1 > max {
            out.push('…');
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn market(code: &str, locale: &str, country: &str, default: bool) -> MarketCtx {
        MarketCtx {
            id: Uuid::now_v7(),
            code: code.into(),
            name: code.into(),
            currency: Currency::Czk,
            default_locale: locale.into(),
            locales: vec![locale.into()],
            country_codes: vec![country.into()],
            price_list_id: None,
            is_default: default,
            returns: ReturnsOffer::default(),
            base_url: Some(format!("https://{code}.example")),
        }
    }

    fn ctx(markets: Vec<MarketCtx>) -> Context {
        Context {
            tenant_id: Uuid::nil(),
            shop_name: "Shop".into(),
            market: markets[0].clone(),
            locale: markets[0].default_locale.clone(),
            base_url: markets[0].base_url.clone().unwrap_or_default(),
            account_base: "https://shop.accounts.example".into(),
            markets,
            now: Utc::now(),
            origin: None,
            artifact: None,
        }
    }

    #[test]
    fn hreflang_alternates_cover_markets_and_default() {
        let c = ctx(vec![
            market("cz", "cs", "CZ", true),
            market("sk", "sk", "SK", false),
        ]);
        let alts = alternates(&c, |m, _| Some(format!("/p/{}", m.code)));
        let got: Vec<(&str, &str)> = alts
            .iter()
            .map(|a| (a.locale.as_str(), a.href.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("cs-CZ", "https://cz.example/p/cz"),
                ("x-default", "https://cz.example/p/cz"),
                ("sk-SK", "https://sk.example/p/sk"),
            ]
        );
        // A page missing in a market has no alternate there.
        let alts = alternates(&c, |m, _| (m.code == "cz").then(|| "/x".to_owned()));
        assert_eq!(alts.len(), 2);
        // One market alone: nothing to alternate with.
        assert!(
            alternates(&ctx(vec![market("cz", "cs", "CZ", true)]), |_, _| Some(
                "/".into()
            ))
            .is_empty()
        );
    }

    #[test]
    fn non_default_locales_get_a_prefix_everywhere() {
        let mut cz = market("cz", "cs", "CZ", true);
        cz.locales = vec!["cs".into(), "en".into()];
        let mut c = ctx(vec![cz, market("sk", "sk", "SK", false)]);
        assert_eq!(c.path("/c/x"), "/c/x");
        assert_eq!(c.base_path(), "");
        c.locale = "en".into();
        assert_eq!(c.path("/c/x"), "/en/c/x");
        assert_eq!(c.path("/"), "/en");
        assert_eq!(c.base_path(), "/en");
        assert_eq!(c.page_url("/p/y"), "https://cz.example/en/p/y");
        assert_eq!(c.url("/media/a.avif"), "https://cz.example/media/a.avif");
        let alts = alternates(&c, |_, l| Some(format!("/p/{l}")));
        let got: Vec<(&str, &str)> = alts
            .iter()
            .map(|a| (a.locale.as_str(), a.href.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("cs-CZ", "https://cz.example/p/cs"),
                ("x-default", "https://cz.example/p/cs"),
                ("en-CZ", "https://cz.example/en/p/en"),
                ("sk-SK", "https://sk.example/p/sk"),
            ]
        );
        // One market with two locales still alternates between them.
        let mut solo = market("cz", "cs", "CZ", true);
        solo.locales = vec!["cs".into(), "en".into()];
        assert_eq!(
            alternates(&ctx(vec![solo]), |_, _| Some("/".into())).len(),
            3
        );
    }

    #[test]
    fn text_falls_back_to_default_locale_then_any() {
        let mut c = ctx(vec![market("sk", "sk", "SK", true)]);
        c.locale = "en".into();
        assert_eq!(
            c.text(&serde_json::json!({"sk": "Farba", "cs": "Barva"}))
                .as_deref(),
            Some("Farba")
        );
        assert_eq!(
            c.text(&serde_json::json!({"cs": "Barva"})).as_deref(),
            Some("Barva")
        );
        assert_eq!(c.text(&serde_json::json!("x")), None);
    }

    #[test]
    fn excerpts_strip_tags_and_cut_on_words() {
        assert_eq!(
            plain_excerpt("<p>Měkké <b>tričko</b> z&nbsp;bavlny.</p>", 100),
            "Měkké tričko z bavlny."
        );
        assert_eq!(plain_excerpt("<p>one two three</p>", 8), "one two…");
    }

    #[test]
    fn public_urls() {
        let u = PublicUrls {
            scheme: "http".into(),
            port: Some(8080),
            account_domain: "accounts.localhost".into(),
        };
        assert_eq!(u.base("demo.localhost"), "http://demo.localhost:8080");
        assert_eq!(PublicUrls::default().base("shop.cz"), "https://shop.cz");
    }
}
