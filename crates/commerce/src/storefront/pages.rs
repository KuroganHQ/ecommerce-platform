//! Page models: shop (layout data), home, category and search listings, recommendations and
//! search suggestions (spec §8.2). The product page is in [`super::product`].

use std::collections::{BTreeMap, BTreeSet};

use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;

use super::cards::{self, ProductCard};
use super::content::BlockView;
use super::home_limits::{self, Limits};
use super::home_sections::{
    self, Category, EmptyReason, HomeSectionContent, HomeSectionView, Resolver,
};
use super::images::{self, Image};
use super::listing::{self, Facet, FacetKind, ListingQuery, PER_PAGE, Sort};
use super::product::{breadcrumb_ld, category_trail, home_link};
use super::{
    Alternate, CacheHints, Context, Link, PlatformLink, Search, Seo, alternates, locale_path,
    messages, plain_excerpt,
};
use crate::catalog::{I18n, check_i18n};
use crate::checkout::i18n_text;
use crate::experiments;
use crate::home::sections::{HomeSectionKind, MAX_PRODUCTS};
use crate::home::{self, HeroLimits, HomeHero, HomeSection, Shown};
use crate::markets::{ReturnsOffer, invalid};
use crate::media::AssetVariant;
use crate::money::MoneyView;
use crate::recommendations::Strategy;
use crate::recommendations::engine::{self, Target, Visitor};
use crate::themes;

// ---------------------------------------------------------------------------------------
// Shop

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct MenuItem {
    pub label: String,
    pub href: String,
    pub children: Vec<Link>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Menus {
    pub main: Vec<MenuItem>,
    pub footer: Vec<MenuItem>,
}

pub use crate::consent::ConsentPurpose;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ConsentConfig {
    /// Purposes the banner asks for (A20).
    pub purposes: Vec<ConsentPurpose>,
    pub policy_url: String,
    /// Version of the consent texts; post it back with the choice (`POST /_p/consent`).
    pub text_version: String,
    /// The preferences page on the checkout origin.
    pub preferences_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct Tracking {
    /// Share of consented page views that report Web Vitals (spec §9.6).
    pub rum_sample_rate: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Trust {
    /// The slowest delivery of goods in stock in this market; empty when a method has no time set.
    pub delivery: String,
    pub returns: String,
    /// The labels of `payment_methods` (kept for themes written before the marks).
    pub payments: Vec<String>,
    /// The payment methods checkout offers in this market, in checkout order.
    pub payment_methods: Vec<PaymentMark>,
    /// The delivery methods checkout offers in this market, in checkout order.
    pub carriers: Vec<CarrierMark>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PaymentMark {
    pub kind: crate::payments::MethodKind,
    /// The name checkout shows (the merchant's own or the platform's).
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CarrierMark {
    pub carrier: crate::shipping::Carrier,
    /// The merchant's name of the shipping method.
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct MarketLink {
    pub code: String,
    pub name: String,
    /// hreflang value (`sk-SK`).
    pub locale: String,
    pub currency: String,
    /// Home page of the market.
    pub href: String,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct ShopModel {
    pub name: String,
    /// Show it instead of the name where a light background carries it; `None` = the name.
    pub logo: Option<Image>,
    /// Active locale (`cs`); also the `lang` of pages.
    pub locale: String,
    pub currency: String,
    /// `""` in the market's default locale, else `/<locale>` (spec §9.1). Page-model hrefs
    /// already carry it; themes prefix the links they build themselves (`/search`,
    /// `/p/<slug>`, `/_p/public/*`).
    pub base_path: String,
    /// Locales of this market, the default first, each with its home page URL.
    pub locales: Vec<Alternate>,
    /// Where the checkout button goes. Same-origin shop: the C10 start
    /// (`https://<shop>/_p/checkout/start`, a form POST). Isolated shop: the checkout origin
    /// (`https://checkout.<shop host>`, A1).
    pub checkout_url: String,
    /// The public withdrawal form (`/withdraw`, A19) of the shop's checkout mode.
    pub withdrawal_url: String,
    /// The market's account origin (`https://<label>.<account domain>`, A1): sign-in and the
    /// customer account.
    pub account_url: String,
    pub currencies: Vec<String>,
    /// The tenant's markets (other shops of the same merchant).
    pub markets: Vec<MarketLink>,
    pub menus: Menus,
    /// Published legal pages (terms, privacy, withdrawal, complaints, ...), except the cookies
    /// page, which is `consent.policy_url`.
    pub legal_pages: Vec<Link>,
    pub consent: ConsentConfig,
    /// Free shipping from this order value (the lowest threshold of the market's active
    /// shipping methods); `None` when no method has one.
    pub free_shipping_threshold: Option<MoneyView>,
    pub tracking: Tracking,
    pub trust: Trust,
    /// Design tokens of the active theme (A6).
    pub tokens: Option<Value>,
    /// Platform UI messages in the active locale (`cart.add` -> "Přidat do košíku").
    pub messages: BTreeMap<String, String>,
    pub seo: Seo,
    pub cache: CacheHints,
}

fn t(ctx: &Context, key: &str) -> String {
    messages::text(&ctx.locale, key).to_owned()
}

fn link(ctx: &Context, key: &str, href: &str) -> Link {
    Link {
        label: t(ctx, key),
        href: ctx.path(href),
    }
}

struct CategoryRow {
    id: Uuid,
    parent_id: Option<Uuid>,
    name: String,
    slug: String,
    image: Option<Value>,
}

/// Top two levels of the category tree, and the categories `also`, in the request locale.
async fn category_tree(
    tx: &mut TenantTx,
    ctx: &Context,
    also: &[Uuid],
) -> Result<Vec<CategoryRow>, Error> {
    Ok(sqlx::query_as!(
        CategoryRow,
        r#"SELECT c.id, c.parent_id, t.name AS "name!", t.slug AS "slug!", a.variants AS "image?"
           FROM categories c
           CROSS JOIN LATERAL (
               SELECT name, slug FROM category_translations ct WHERE ct.category_id = c.id
               ORDER BY (ct.locale = $1) DESC, (ct.locale = $2) DESC, ct.locale LIMIT 1
           ) t
           LEFT JOIN assets a ON a.id = c.image_asset_id AND a.status = 'ready'
           WHERE c.parent_id IS NULL
              OR c.parent_id IN (SELECT id FROM categories WHERE parent_id IS NULL)
              OR c.id = ANY($3)
           ORDER BY c.position, c.id"#,
        ctx.locale,
        ctx.market.default_locale,
        also
    )
    .fetch_all(&mut **tx)
    .await?)
}

async fn logo(tx: &mut TenantTx, ctx: &Context) -> Result<Option<Image>, Error> {
    let variants = sqlx::query_scalar!(
        "SELECT a.variants FROM email_settings s
         JOIN assets a ON a.id = s.logo_asset_id AND a.status = 'ready'
         WHERE s.logo_in_shop"
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(variants.and_then(|v| image_from(&v, &ctx.shop_name)))
}

pub async fn shop(
    tx: &mut TenantTx,
    ctx: &Context,
    payments: &crate::payments::Payments,
) -> Result<ShopModel, Error> {
    use crate::content::menus;
    // The merchant's `main` menu, else the top two levels of the category tree.
    let main = match menus::entries(tx, "main").await? {
        Some(entries) => super::content::resolve_menu(tx, ctx, &entries).await?,
        None => {
            let tree = category_tree(tx, ctx, &[]).await?;
            tree.iter()
                .filter(|c| c.parent_id.is_none())
                .map(|c| MenuItem {
                    label: c.name.clone(),
                    href: ctx.path(&format!("/c/{}", c.slug)),
                    children: tree
                        .iter()
                        .filter(|k| k.parent_id == Some(c.id))
                        .map(|k| Link {
                            label: k.name.clone(),
                            href: ctx.path(&format!("/c/{}", k.slug)),
                        })
                        .collect(),
                })
                .collect()
        }
    };
    let footer = match menus::entries(tx, "footer").await? {
        Some(entries) => super::content::resolve_menu(tx, ctx, &entries).await?,
        None => Vec::new(),
    };
    let (legal_pages, cookies_page) = super::content::legal_links(tx, ctx).await?;
    let markets = ctx
        .markets
        .iter()
        .filter_map(|m| {
            Some(MarketLink {
                code: m.code.clone(),
                name: m.name.clone(),
                locale: m.hreflang(),
                currency: m.currency.code().into(),
                href: format!("{}/", m.base_url.as_ref()?),
                current: m.id == ctx.market.id,
            })
        })
        .collect();
    let tokens = themes::active_tokens(tx).await?;
    // Only what checkout really offers here: the footer must not promise other methods.
    let payment_methods: Vec<PaymentMark> = crate::payments::methods(tx, payments, ctx.market.id)
        .await?
        .into_iter()
        .filter(|m| m.enabled && m.available)
        .map(|m| PaymentMark {
            kind: m.kind,
            label: crate::checkout::payment_name(ctx, &m),
        })
        .collect();
    let methods = crate::shipping::offered(tx, &ctx.market, None).await?;
    let calendar = crate::dispatch::get(tx).await?;
    let days = crate::shipping::DeliveryDays::across(&methods);
    let dated = days.filter(|_| !calendar.is_default());
    let delivery = match (dated, days) {
        (Some(days), _) => {
            let date = days.ordered_at(ctx.now, &calendar).to;
            let date = messages::short_date(&ctx.locale, date);
            messages::format(&ctx.locale, "trust.delivery.date", &[("date", &date)])
        }
        (None, Some(days)) => {
            let days = days.to.max(1);
            let key = if days == 1 {
                "trust.delivery.one"
            } else {
                "trust.delivery.other"
            };
            messages::format(&ctx.locale, key, &[("count", &days.to_string())])
        }
        (None, None) => String::new(),
    };
    let carriers = methods
        .into_iter()
        .map(|m| CarrierMark {
            carrier: m.carrier,
            label: crate::checkout::i18n_text(ctx, &m.name_i18n).unwrap_or_default(),
        })
        .filter(|m| !m.label.is_empty())
        .collect();
    let links = super::links(tx, ctx).await?;
    Ok(ShopModel {
        name: ctx.shop_name.clone(),
        logo: logo(tx, ctx).await?,
        locale: ctx.locale.clone(),
        currency: ctx.market.currency.code().into(),
        base_path: ctx.base_path(),
        checkout_url: links.href(PlatformLink::CheckoutEntry),
        withdrawal_url: links.href(PlatformLink::WithdrawalForm),
        account_url: ctx.account_url(""),
        locales: ctx
            .market
            .locales_default_first()
            .map(|l| Alternate {
                locale: l.to_owned(),
                href: ctx.url(&locale_path(&ctx.market.default_locale, l, "/")),
            })
            .collect(),
        currencies: vec![ctx.market.currency.code().into()],
        markets,
        menus: Menus { main, footer },
        legal_pages,
        consent: ConsentConfig {
            purposes: vec![
                ConsentPurpose::Analytics,
                ConsentPurpose::Ads,
                ConsentPurpose::Personalization,
            ],
            policy_url: cookies_page.unwrap_or_else(|| ctx.path("/pages/cookies")),
            text_version: crate::consent::TEXT_VERSION.into(),
            preferences_url: links.href(PlatformLink::Consent),
        },
        free_shipping_threshold: crate::shipping::lowest_free_threshold(tx, &ctx.market)
            .await?
            .map(|t| ctx.money(t)),
        tracking: Tracking {
            rum_sample_rate: 0.1,
        },
        trust: Trust {
            delivery,
            returns: returns_line(ctx),
            payments: payment_methods.iter().map(|m| m.label.clone()).collect(),
            payment_methods,
            carriers,
        },
        tokens,
        messages: messages::catalog(&ctx.locale).clone(),
        seo: Seo {
            title: ctx.shop_name.clone(),
            description: String::new(),
            canonical: ctx.page_url("/"),
            alternates: alternates(ctx, |_, _| Some("/".into())),
            json_ld: vec![serde_json::json!({
                "@context": "https://schema.org",
                "@type": "Organization",
                "name": ctx.shop_name,
                "url": ctx.page_url("/"),
            })],
            robots: None,
        },
        cache: CacheHints::public(300, vec!["shop".into()])
            .until(dated.map(|_| calendar.dates_hold_until(ctx.now))),
    })
}

fn returns_line(ctx: &Context) -> String {
    let ReturnsOffer { days, free } = ctx.market.returns;
    let Some(days) = days else {
        return t(ctx, "trust.returns");
    };
    let key = if free {
        "trust.returns.days_free"
    } else {
        "trust.returns.days"
    };
    messages::format(&ctx.locale, key, &[("days", &days.to_string())])
}

// ---------------------------------------------------------------------------------------
// Home

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Hero {
    pub title: String,
    pub subtitle: String,
    pub image: Option<Image>,
    pub cta: Link,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CategoryTile {
    pub label: String,
    pub href: String,
    pub image: Option<Image>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct HomePage {
    /// What the page shows, in this order.
    pub sections: Vec<HomeSectionView>,
    /// The hero of `sections`, for themes written before them; so are the next four fields.
    pub hero: Hero,
    /// Every main category of the shop.
    pub categories: Vec<CategoryTile>,
    /// Public home recommendations: an open seasonal collection, else the market's best
    /// sellers (newest products in a shop without sales). Personal picks ("for you") are a
    /// separate, private request (`/recommendations?context=home` via `/_p/recommendations`).
    pub featured: Vec<ProductCard>,
    /// Where `featured` comes from (`seasonal`, `bestsellers`, `newest`).
    pub featured_strategy: Option<Strategy>,
    /// The seasonal collection's heading, if `featured` is one.
    pub featured_title: Option<String>,
    pub seo: Seo,
    pub cache: CacheHints,
}

/// Texts that replace the home hero's: an experiment arm's `config.hero`, and the copy a promoted
/// arm leaves on the home page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HeroCopy {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<I18n>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<I18n>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cta: Option<I18n>,
}

impl HeroCopy {
    pub(crate) fn validate(&self, limits: HeroLimits) -> Result<(), Error> {
        let fields = [
            ("hero title", &self.title, limits.title),
            ("hero subtitle", &self.subtitle, limits.subtitle),
            ("hero cta", &self.cta, limits.cta),
        ];
        if fields.iter().all(|(_, texts, _)| texts.is_none()) {
            return Err(invalid(
                experiments::CONFIG,
                "the hero copy needs a title, a subtitle or a call to action",
            ));
        }
        for (field, texts, max) in fields {
            if let Some(texts) = texts {
                check_i18n(field, experiments::CONFIG, texts, max, true)?;
            }
        }
        Ok(())
    }

    pub(crate) fn apply(&self, ctx: &Context, home: &mut HomePage) {
        let text = |t: &Option<I18n>| t.as_ref().and_then(|t| i18n_text(ctx, t));
        if let Some(t) = text(&self.title) {
            home.hero.title = t;
        }
        if let Some(t) = text(&self.subtitle) {
            home.hero.subtitle = t;
        }
        if let Some(t) = text(&self.cta) {
            home.hero.cta.label = t;
        }
        if let Some(HomeSectionContent::Hero(hero)) =
            home.sections.first_mut().map(|s| &mut s.content)
        {
            hero.clone_from(&home.hero);
        }
    }
}

pub(crate) async fn standard_hero(
    tx: &mut TenantTx,
    locales: &BTreeSet<String>,
) -> Result<HeroCopy, Error> {
    let shop_name = sqlx::query_scalar!(
        "SELECT name FROM platform.tenants WHERE id = $1",
        tx.tenant_id()
    )
    .fetch_one(&mut **tx)
    .await?;
    let texts = |text: &dyn Fn(&str) -> String| {
        Some(locales.iter().map(|l| (l.clone(), text(l))).collect())
    };
    Ok(HeroCopy {
        title: texts(&|l| messages::text(l, "home.hero_title").to_owned()),
        subtitle: texts(&|_| shop_name.clone()),
        cta: texts(&|l| messages::text(l, "home.hero_cta").to_owned()),
    })
}

pub(crate) async fn hero_now(tx: &mut TenantTx, asked: &HeroCopy) -> Result<HeroCopy, Error> {
    let own = home::hero(tx, Shown::Live).await?;
    let locales = [&asked.title, &asked.subtitle, &asked.cta]
        .into_iter()
        .flatten()
        .flat_map(|texts| texts.keys().cloned())
        .collect();
    let standard = standard_hero(tx, &locales).await?;
    let now = |asked: &Option<I18n>, own: Option<I18n>, standard: Option<I18n>| {
        let texts = own.or(standard).unwrap_or_default();
        asked.as_ref().map(|asked| {
            texts
                .into_iter()
                .filter(|(l, _)| asked.contains_key(l))
                .collect()
        })
    };
    Ok(HeroCopy {
        title: now(&asked.title, own.title, standard.title),
        subtitle: now(&asked.subtitle, own.subtitle, standard.subtitle),
        cta: now(&asked.cta, own.cta, standard.cta),
    })
}

fn image_from(variants: &Value, alt: &str) -> Option<Image> {
    let v: Vec<AssetVariant> = serde_json::from_value(variants.clone()).ok()?;
    images::from_variants(&v, alt.to_owned())
}

pub(crate) fn home_picture(variants: &Value, alt: &str) -> Option<Image> {
    let v: Vec<AssetVariant> = serde_json::from_value(variants.clone()).ok()?;
    images::from_variants(&images::without_heavy(v), alt.to_owned())
}

/// The first product image in a category subtree (category tiles without their own image).
async fn category_image(
    tx: &mut TenantTx,
    category_id: Uuid,
    alt: &str,
) -> Result<Option<Image>, Error> {
    let variants = sqlx::query_scalar!(
        r#"WITH RECURSIVE subtree AS (
               SELECT id FROM categories WHERE id = $1
               UNION ALL
               SELECT c.id FROM categories c JOIN subtree s ON c.parent_id = s.id
           )
           SELECT a.variants FROM product_categories pc
           JOIN products p ON p.id = pc.product_id AND p.status = 'active'
           JOIN product_media pm ON pm.product_id = p.id
           JOIN assets a ON a.id = pm.asset_id AND a.status = 'ready'
           WHERE pc.category_id IN (SELECT id FROM subtree)
           ORDER BY pc.position, p.id, pm.position LIMIT 1"#,
        category_id
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(variants.and_then(|v| home_picture(&v, alt)))
}

pub(super) async fn asset_image(
    tx: &mut TenantTx,
    id: Uuid,
    alt: &str,
) -> Result<Option<Image>, Error> {
    let variants = sqlx::query_scalar!(
        "SELECT variants FROM assets WHERE id = $1 AND status = 'ready'",
        id
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(variants.and_then(|v| home_picture(&v, alt)))
}

async fn product_picture(tx: &mut TenantTx, product: &ProductCard) -> Result<Option<Image>, Error> {
    let Some(shown) = product.images.first() else {
        return Ok(None);
    };
    let media = cards::media(tx, &[product.id], Some(1)).await?;
    Ok(media
        .first()
        .and_then(|m| home_picture(&m.variants, &shown.alt)))
}

pub async fn home(
    tx: &mut TenantTx,
    ctx: &Context,
    search: Option<Search<'_>>,
    shown: Shown,
) -> Result<HomePage, Error> {
    Ok(home_and_gaps(tx, ctx, search, shown).await?.0)
}

pub(crate) async fn home_and_gaps(
    tx: &mut TenantTx,
    ctx: &Context,
    search: Option<Search<'_>>,
    shown: Shown,
) -> Result<(HomePage, Vec<(String, EmptyReason)>), Error> {
    let page = home::page(tx, shown).await?;
    render_home(tx, ctx, search, shown, page).await
}

pub(crate) async fn render_home(
    tx: &mut TenantTx,
    ctx: &Context,
    search: Option<Search<'_>>,
    shown: Shown,
    (hero, below): (HomeHero, Vec<HomeSection>),
) -> Result<(HomePage, Vec<(String, EmptyReason)>), Error> {
    let mut sections = vec![HomeSection::hero(hero)];
    sections.extend(below);
    render(tx, ctx, search, shown, &sections, None).await
}

/// What the sections of a content page take from the page around them.
#[derive(Clone, Copy)]
pub(super) struct PageOfSections<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    pub text: &'a [BlockView],
}

type Rendered = (
    Vec<HomeSectionView>,
    Vec<(String, EmptyReason)>,
    Vec<String>,
);

/// The sections of a content page, the ones without content, and the purge tags they add. A page
/// with only its text reads nothing more and adds no tags.
pub(super) async fn content_sections(
    tx: &mut TenantTx,
    ctx: &Context,
    search: Option<Search<'_>>,
    shown: Shown,
    sections: &[HomeSection],
    page: PageOfSections<'_>,
) -> Result<Rendered, Error> {
    if let [section] = sections
        && matches!(section.kind, HomeSectionKind::PageText { .. })
    {
        let mut views = Vec::new();
        let mut gaps = Vec::new();
        if section.shows_in(ctx.market.id) {
            let id = section.id.clone();
            match home_sections::page_text(page.text) {
                Ok(content) => views.push(HomeSectionView { id, content }),
                Err(reason) => gaps.push((id, reason)),
            }
        }
        return Ok((views, gaps, Vec::new()));
    }
    let (home, gaps) = render(tx, ctx, search, shown, sections, Some(page)).await?;
    Ok((home.sections, gaps, home.cache.tags))
}

async fn render(
    tx: &mut TenantTx,
    ctx: &Context,
    search: Option<Search<'_>>,
    shown: Shown,
    sections: &[HomeSection],
    of: Option<PageOfSections<'_>>,
) -> Result<(HomePage, Vec<(String, EmptyReason)>), Error> {
    let own_hero = sections.iter().find_map(|s| match &s.kind {
        HomeSectionKind::Hero(hero) => Some(hero),
        _ => None,
    });
    let hero = own_hero.cloned().unwrap_or_default();
    let version = match &ctx.artifact {
        Some(id) => themes::Version::Artifact(id),
        None => themes::Version::Live,
    };
    let components = themes::shows(tx, version).await?.components;
    let picked = home_sections::picked_categories(sections, &components);
    let mut found = Vec::new();
    for c in category_tree(tx, ctx, &picked).await? {
        let main = c.parent_id.is_none();
        if !main && !picked.contains(&c.id) {
            continue;
        }
        let image = match &c.image {
            Some(v) => home_picture(v, &c.name),
            None => category_image(tx, c.id, &c.name).await?,
        };
        found.push(Category {
            id: c.id,
            main,
            tile: CategoryTile {
                href: ctx.path(&format!("/c/{}", c.slug)),
                label: c.name,
                image,
            },
        });
    }
    let categories: Vec<CategoryTile> = found
        .iter()
        .filter(|c| c.main)
        .map(|c| c.tile.clone())
        .collect();
    let most = match shown {
        Shown::Limits => 3 * MAX_PRODUCTS,
        Shown::Live | Shown::DraftOrLive | Shown::Components { .. } => MAX_PRODUCTS,
    };
    let recommended =
        recommendations(tx, ctx, &Target::Home, &Visitor::default(), most, false).await?;
    let featured = recommended.products;
    let cta = categories.first().map_or_else(
        || link(ctx, "home.hero_cta", "/"),
        |c| Link {
            label: t(ctx, "home.hero_cta"),
            href: c.href.clone(),
        },
    );
    let tags = std::iter::once("home".to_owned())
        .chain(featured.iter().map(|c| format!("product:{}", c.id)))
        .collect();
    let mut page = HomePage {
        sections: Vec::new(),
        hero: Hero {
            title: of.map_or_else(|| t(ctx, "home.hero_title"), |page| page.title.to_owned()),
            subtitle: of.map_or_else(|| ctx.shop_name.clone(), |page| page.subtitle.to_owned()),
            image: None,
            cta,
        },
        categories,
        featured,
        featured_strategy: recommended.strategy,
        featured_title: recommended.title,
        seo: Seo {
            title: ctx.shop_name.clone(),
            description: ctx.shop_name.clone(),
            canonical: ctx.page_url("/"),
            alternates: alternates(ctx, |_, _| Some("/".into())),
            json_ld: vec![serde_json::json!({
                "@context": "https://schema.org",
                "@type": "WebSite",
                "name": ctx.shop_name,
                "url": ctx.page_url("/"),
                "potentialAction": {
                    "@type": "SearchAction",
                    "target": ctx.page_url("/search?q={query}"),
                    "query-input": "required name=query",
                },
            })],
            robots: None,
        },
        cache: match shown {
            Shown::Live => CacheHints::public(60, tags),
            Shown::DraftOrLive | Shown::Limits | Shown::Components { .. } => CacheHints::private(),
        },
    };
    let limits = match shown {
        Shown::Limits => Some(Limits::Sections),
        Shown::Components { page } => Some(Limits::Components {
            all: &components,
            page,
        }),
        Shown::Live | Shown::DraftOrLive => None,
    };
    if let Some(limits) = limits {
        home_limits::fill(tx, ctx, &mut page, limits).await?;
        return Ok((page, Vec::new()));
    }
    hero.copy().apply(ctx, &mut page);
    page.seo.description.clone_from(&page.hero.subtitle);
    let own = match &hero.image {
        Some(own) => {
            let alt = i18n_text(ctx, &own.alt).unwrap_or_default();
            asset_image(tx, own.asset_id, &alt).await?
        }
        None => None,
    };
    page.hero.image = match (own, page.featured.first()) {
        (Some(own), _) => Some(own),
        (None, Some(product)) if of.is_none() => product_picture(tx, product).await?,
        (None, _) => None,
    };
    let text = of.map_or(&[][..], |page| page.text);
    let gaps = Resolver::new(ctx, search, &found, &components, text)
        .fill(tx, &mut page, sections)
        .await?;
    Ok((page, gaps))
}

// ---------------------------------------------------------------------------------------
// Listings (category, search)

/// Query parameters of a listing URL: `sort`, `page`, `q`; every other key is a facet filter
/// (`?color=red&color=blue&size=m`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListingParams {
    pub sort: Option<Sort>,
    pub page: u32,
    pub q: Option<String>,
    pub filters: BTreeMap<String, BTreeSet<String>>,
}

/// The search engine's limits (WP7): more facets or values are ignored, never a 422.
const MAX_FILTER_KEYS: usize = 10;
const MAX_FILTER_VALUES: usize = 20;

impl ListingParams {
    pub fn from_pairs(pairs: &[(String, String)]) -> Self {
        let mut out = Self {
            page: 1,
            ..Self::default()
        };
        for (k, v) in pairs {
            match k.as_str() {
                "sort" => out.sort = Sort::parse(v),
                "page" => out.page = v.parse().unwrap_or(1).max(1),
                "q" => out.q = Some(v.chars().take(100).collect()),
                // Facet filters are `f.<facet key>` (the search engine's keys, WP7); anything
                // else in the URL (utm_*, ...) is ignored.
                _ => {
                    let Some(key) = k.strip_prefix("f.") else {
                        continue;
                    };
                    // The same key rule as the search engine (`opt.<code>`, `param.<code>`,
                    // `brand`).
                    let valid_key = key == "brand"
                        || key
                            .strip_prefix("opt.")
                            .or_else(|| key.strip_prefix("param."))
                            .is_some_and(crate::catalog::code_valid);
                    if !valid_key
                        || v.trim().is_empty()
                        || v.chars().count() > 200
                        || (out.filters.len() >= MAX_FILTER_KEYS && !out.filters.contains_key(key))
                    {
                        continue;
                    }
                    let set = out.filters.entry(key.to_owned()).or_default();
                    if set.len() < MAX_FILTER_VALUES {
                        set.insert(v.clone());
                    }
                }
            }
        }
        out
    }

    /// `path?query` with the given state (sorted keys, defaults omitted).
    fn href(
        path: &str,
        q: Option<&str>,
        filters: &BTreeMap<String, BTreeSet<String>>,
        sort: Sort,
        page: u32,
    ) -> String {
        let mut ser: Vec<(String, String)> = Vec::new();
        if let Some(q) = q {
            ser.push(("q".into(), q.into()));
        }
        for (k, vs) in filters {
            for v in vs {
                ser.push((format!("f.{k}"), v.clone()));
            }
        }
        if sort != Sort::Recommended {
            ser.push(("sort".into(), sort.as_str().into()));
        }
        if page > 1 {
            ser.push(("page".into(), page.to_string()));
        }
        if ser.is_empty() {
            path.to_owned()
        } else {
            let query: Vec<String> = ser
                .iter()
                .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
                .collect();
            format!("{path}?{}", query.join("&"))
        }
    }
}

/// Percent-encoding for query components (RFC 3986 unreserved characters kept).
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CategoryView {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub description_html: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FacetValueView {
    pub value: String,
    pub label: String,
    pub selected: bool,
    /// Selecting it would give no result (counts are not shown, A23).
    pub disabled: bool,
    /// The listing URL with this value toggled.
    pub href: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FacetView {
    /// Facet key (`opt.color`, `param.material`, `brand`); the listing query parameter is
    /// `f.<key>` (`?f.opt.color=red`).
    pub key: String,
    pub label: String,
    pub kind: FacetKind,
    pub values: Vec<FacetValueView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SortOption {
    pub value: Sort,
    pub label: String,
    pub selected: bool,
    pub href: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Pagination {
    pub page: u32,
    pub pages: u32,
    pub prev: Option<String>,
    pub next: Option<String>,
}

/// A category page or search results.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct ListingPage {
    pub title: String,
    /// The category (absent on search results).
    pub category: Option<CategoryView>,
    /// The search query (absent on category pages).
    pub query: Option<String>,
    pub subcategories: Vec<Link>,
    pub breadcrumbs: Vec<Link>,
    pub facets: Vec<FacetView>,
    pub sort: Vec<SortOption>,
    pub products: Vec<ProductCard>,
    pub total: u32,
    pub pagination: Pagination,
    pub seo: Seo,
    pub cache: CacheHints,
}

fn facet_views(
    path: &str,
    q: Option<&str>,
    facets: Vec<Facet>,
    applied: &BTreeMap<String, BTreeSet<String>>,
    sort: Sort,
) -> Vec<FacetView> {
    facets
        .into_iter()
        .map(|f| FacetView {
            values: f
                .values
                .into_iter()
                .map(|v| {
                    let mut filters = applied.clone();
                    let set = filters.entry(f.key.clone()).or_default();
                    if !set.remove(&v.value) {
                        set.insert(v.value.clone());
                    }
                    filters.retain(|_, s| !s.is_empty());
                    FacetValueView {
                        href: ListingParams::href(path, q, &filters, sort, 1),
                        value: v.value,
                        label: v.label,
                        selected: v.selected,
                        disabled: v.disabled,
                    }
                })
                .collect(),
            key: f.key,
            label: f.label,
            kind: f.kind,
        })
        .collect()
}

pub(crate) struct CategoryHit {
    pub id: Uuid,
    pub locale: String,
    pub name: String,
    slug: String,
    description_html: String,
    seo_title: Option<String>,
    seo_description: Option<String>,
}

async fn listing_page(
    tx: &mut TenantTx,
    ctx: &Context,
    search: Option<Search<'_>>,
    path: &str,
    params: &ListingParams,
    category: Option<&CategoryHit>,
) -> Result<(ListingPage, listing::Listing), Error> {
    let sort = params.sort.unwrap_or_default();
    let q = ListingQuery {
        category_id: category.map(|c| c.id),
        search: if category.is_none() {
            params.q.clone().or(Some(String::new()))
        } else {
            None
        },
        filters: params.filters.clone(),
        sort,
        page: params.page,
        per_page: PER_PAGE,
    };
    let found = listing::find(tx, ctx, search, &q).await?;
    let products = cards::cards(tx, ctx, &found.product_ids).await?;
    let query = if category.is_none() {
        params.q.as_deref()
    } else {
        None
    };
    let href = |page: u32| ListingParams::href(path, query, &found.applied, sort, page);
    let sort_options = Sort::ALL
        .into_iter()
        .map(|s| SortOption {
            value: s,
            label: t(ctx, &format!("sort.{}", s.as_str())),
            selected: s == sort,
            href: ListingParams::href(path, query, &found.applied, s, 1),
        })
        .collect();
    let page = ListingPage {
        title: String::new(),
        category: category.map(|c| CategoryView {
            id: c.id,
            slug: c.slug.clone(),
            name: c.name.clone(),
            description_html: c.description_html.clone(),
        }),
        query: query.map(str::to_owned),
        subcategories: Vec::new(),
        breadcrumbs: Vec::new(),
        facets: facet_views(path, query, found.facets.clone(), &found.applied, sort),
        sort: sort_options,
        total: found.total,
        pagination: Pagination {
            page: found.page,
            pages: found.pages,
            prev: (found.page > 1).then(|| href(found.page - 1)),
            next: (found.page < found.pages).then(|| href(found.page + 1)),
        },
        cache: CacheHints::public(
            60,
            products
                .iter()
                .map(|c| format!("product:{}", c.id))
                .chain(category.map(|c| format!("category:{}", c.id)))
                .collect(),
        ),
        products,
        seo: Seo {
            title: String::new(),
            description: String::new(),
            canonical: String::new(),
            alternates: Vec::new(),
            json_ld: Vec::new(),
            robots: None,
        },
    };
    Ok((page, found))
}

/// The category at `slug` (in the request locale, else any locale) in its best translation.
pub(crate) async fn find_category(
    tx: &mut TenantTx,
    ctx: &Context,
    slug: &str,
) -> Result<Option<CategoryHit>, Error> {
    let Some(id) = sqlx::query_scalar!(
        "SELECT category_id FROM category_translations WHERE slug = $1
         ORDER BY (locale = $2) DESC LIMIT 1",
        slug,
        ctx.locale
    )
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(None);
    };
    Ok(sqlx::query_as!(
        CategoryHit,
        r#"SELECT ct.category_id AS id, ct.locale, ct.name, ct.slug, ct.description_html, ct.seo_title,
                  ct.seo_description
           FROM category_translations ct WHERE ct.category_id = $1
           ORDER BY (ct.locale = $2) DESC, (ct.locale = $3) DESC, ct.locale LIMIT 1"#,
        id,
        ctx.locale,
        ctx.market.default_locale
    )
    .fetch_optional(&mut **tx)
    .await?)
}

/// `GET /pages/category/{slug}`: `None` for an unknown slug.
pub async fn category(
    tx: &mut TenantTx,
    ctx: &Context,
    search: Option<Search<'_>>,
    slug: &str,
    params: &ListingParams,
) -> Result<Option<ListingPage>, Error> {
    let Some(cat) = find_category(tx, ctx, slug).await? else {
        return Ok(None);
    };
    let path = ctx.path(&format!("/c/{}", cat.slug));
    let (mut page, found) = listing_page(tx, ctx, search, &path, params, Some(&cat)).await?;
    let mut breadcrumbs = vec![home_link(ctx)];
    breadcrumbs.extend(category_trail(tx, ctx, cat.id).await?);
    page.subcategories = sqlx::query!(
        r#"SELECT t.name AS "name!", t.slug AS "slug!" FROM categories c
           CROSS JOIN LATERAL (
               SELECT name, slug FROM category_translations ct WHERE ct.category_id = c.id
               ORDER BY (ct.locale = $2) DESC, (ct.locale = $3) DESC, ct.locale LIMIT 1
           ) t
           WHERE c.parent_id = $1 ORDER BY c.position, c.id"#,
        cat.id,
        ctx.locale,
        ctx.market.default_locale
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| Link {
        label: r.name,
        href: ctx.path(&format!("/c/{}", r.slug)),
    })
    .collect();
    let slugs: BTreeMap<String, String> = sqlx::query!(
        "SELECT locale, slug FROM category_translations WHERE category_id = $1",
        cat.id
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| (r.locale, r.slug))
    .collect();
    let filtered = !found.applied.is_empty() || params.sort.is_some_and(|s| s != Sort::Recommended);
    page.title = cat.name.clone();
    page.seo = Seo {
        title: cat
            .seo_title
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("{} | {}", cat.name, ctx.shop_name)),
        description: cat
            .seo_description
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                let d = plain_excerpt(&cat.description_html, 160);
                if d.is_empty() {
                    messages::format(
                        &ctx.locale,
                        "listing.count",
                        &[("count", &found.total.to_string())],
                    )
                } else {
                    d
                }
            }),
        // Filtered and re-sorted URLs are noindex with a canonical to the category (§9.5);
        // pagination keeps a self-canonical.
        canonical: if filtered {
            ctx.url(&path)
        } else {
            ctx.url(&ListingParams::href(
                &path,
                None,
                &BTreeMap::new(),
                Sort::Recommended,
                found.page,
            ))
        },
        alternates: if filtered || found.page > 1 {
            Vec::new()
        } else {
            alternates(ctx, |m, l| {
                slugs
                    .get(l)
                    .or_else(|| slugs.get(&m.default_locale))
                    .map(|s| format!("/c/{s}"))
            })
        },
        json_ld: vec![breadcrumb_ld(ctx, &breadcrumbs)],
        robots: filtered.then(|| "noindex,follow".into()),
    };
    page.breadcrumbs = breadcrumbs;
    Ok(Some(page))
}

/// `GET /pages/search?q=`: search results (WP7 engine, Postgres name search as fallback).
pub async fn search(
    tx: &mut TenantTx,
    ctx: &Context,
    search: Option<Search<'_>>,
    params: &ListingParams,
) -> Result<ListingPage, Error> {
    let path = ctx.path("/search");
    let (mut page, _) = listing_page(tx, ctx, search, &path, params, None).await?;
    let q = params.q.clone().unwrap_or_default();
    page.title = messages::format(&ctx.locale, "search.results_for", &[("q", &q)]);
    page.breadcrumbs = vec![home_link(ctx)];
    page.seo = Seo {
        title: format!("{} | {}", page.title, ctx.shop_name),
        description: String::new(),
        canonical: ctx.url(&path),
        alternates: Vec::new(),
        json_ld: Vec::new(),
        robots: Some("noindex,follow".into()),
    };
    Ok(page)
}

// ---------------------------------------------------------------------------------------
// Recommendations and suggestions

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Recommendations {
    /// The strategy of the first product, so a theme can title the slot ("Frequently bought
    /// together", "For you", ...); absent when there are no products.
    pub strategy: Option<Strategy>,
    /// A merchant collection's heading when the products come from one.
    pub title: Option<String>,
    pub products: Vec<ProductCard>,
    /// Public for the anonymous variant; private (and `Cache-Control: private, no-store`)
    /// when the request carried a cart or a consent subject (A2).
    pub cache: CacheHints,
}

/// Recommendations for `target` (spec §11.2): the strategy chain with visibility filtering and
/// the bestsellers fallback ([`engine::recommend`]). `private`: the request carried visitor
/// data (cart, consent subject), so the result must not be cached.
pub async fn recommendations(
    tx: &mut TenantTx,
    ctx: &Context,
    target: &Target,
    visitor: &Visitor,
    limit: usize,
    private: bool,
) -> Result<Recommendations, Error> {
    let settings = crate::recommendations::settings::get(tx).await?;
    let found = engine::recommend(tx, ctx, &settings, target, visitor, limit).await?;
    let products: Vec<ProductCard> = found.items.into_iter().map(|i| i.product).collect();
    Ok(Recommendations {
        strategy: found.strategy,
        title: found.title,
        cache: if private {
            CacheHints::private()
        } else {
            CacheHints::public(
                300,
                products
                    .iter()
                    .map(|c| format!("product:{}", c.id))
                    .collect(),
            )
        },
        products,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(p: &[(&str, &str)]) -> Vec<(String, String)> {
        p.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect()
    }

    #[test]
    fn params_parse_and_links_roundtrip() {
        let p = ListingParams::from_pairs(&pairs(&[
            ("f.opt.color", "red"),
            ("f.opt.size", "m"),
            ("f.opt.color", "modrá"),
            ("f.param.material", "len"),
            ("sort", "price_asc"),
            ("page", "x"),
            ("utm_source", "x"),
            ("color", "legacy"),
            ("f.nope", "x"),
            ("f.opt.Bad Key", "x"),
            ("f.opt._leading", "x"),
            ("f.opt.size", "  "),
        ]));
        assert_eq!(p.sort, Some(Sort::PriceAsc));
        assert_eq!(p.page, 1);
        assert_eq!(
            p.filters.keys().collect::<Vec<_>>(),
            ["opt.color", "opt.size", "param.material"]
        );
        let href = ListingParams::href("/c/trika", None, &p.filters, Sort::PriceAsc, 2);
        assert_eq!(
            href,
            "/c/trika?f.opt.color=modr%C3%A1&f.opt.color=red&f.opt.size=m&f.param.material=len&sort=price_asc&page=2"
        );
        assert_eq!(
            ListingParams::href("/c/trika", None, &BTreeMap::new(), Sort::Recommended, 1),
            "/c/trika"
        );
        assert_eq!(
            ListingParams::href(
                "/search",
                Some("čepice & co"),
                &BTreeMap::new(),
                Sort::Recommended,
                1
            ),
            "/search?q=%C4%8Depice%20%26%20co"
        );
    }

    #[test]
    fn filter_params_are_bounded() {
        let many: Vec<(String, String)> = (0..100)
            .map(|i| (format!("f.opt.k{i}"), "v".into()))
            .collect();
        assert_eq!(
            ListingParams::from_pairs(&many).filters.len(),
            MAX_FILTER_KEYS
        );
    }

    #[test]
    fn facet_links_toggle_values() {
        let applied = BTreeMap::from([("color".to_owned(), BTreeSet::from(["red".to_owned()]))]);
        let facets = vec![Facet {
            key: "color".into(),
            label: "Barva".into(),
            kind: FacetKind::Option,
            values: vec![
                listing::FacetValue {
                    value: "red".into(),
                    label: "Červená".into(),
                    selected: true,
                    disabled: false,
                },
                listing::FacetValue {
                    value: "blue".into(),
                    label: "Modrá".into(),
                    selected: false,
                    disabled: false,
                },
            ],
        }];
        let views = facet_views("/c/x", None, facets, &applied, Sort::Recommended);
        let hrefs: Vec<&str> = views[0].values.iter().map(|v| v.href.as_str()).collect();
        assert_eq!(hrefs, ["/c/x", "/c/x?f.color=blue&f.color=red"]);
    }
}
