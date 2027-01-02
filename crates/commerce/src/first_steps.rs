use std::collections::HashSet;

use chrono::Utc;
use platform::Error;
use platform::config::DomainConfig;
use platform::db::TenantTx;
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::brand;
use crate::content::legal::{self, CheckCode};
use crate::modules::{ModuleKind, accounts};
use crate::payments::{self, MethodKind, Payments};
use crate::shipping::{self, ShippingMethod};
use crate::storefront::{self, MarketCtx, PublicUrls, cards, cards::VariantData};
use crate::tax::{self, TaxProfile};
use crate::tenancy::{self, DomainState, MovingFrom, ShopDomain};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Product,
    Payment,
    Delivery,
    Company,
    LegalPages,
    Brand,
    Domain,
    TestOrder,
}

/// Who asks for a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StepNeed {
    /// Without it nobody can finish an order.
    Checkout,
    Law,
    Recommended,
}

impl StepKind {
    fn need(self) -> StepNeed {
        match self {
            Self::Product | Self::Payment | Self::Delivery => StepNeed::Checkout,
            Self::Company | Self::LegalPages => StepNeed::Law,
            Self::Brand | Self::Domain | Self::TestOrder => StepNeed::Recommended,
        }
    }
}

/// The first thing a step still lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum StepGap {
    /// The market has no price list, so no product can have a price in it.
    PriceList,
    /// There is no product at all.
    Product,
    /// There is no product at all, and the merchant has a shop elsewhere to bring them from.
    BringProducts,
    /// The products are drafts.
    ProductDraft,
    /// No active product has a price in the market and something to sell.
    ProductNotForSale,
    /// An active product does not name its manufacturer (GPSR). The checkout does not mind.
    Manufacturer,
    /// Checkout offers no way to pay.
    Payment,
    /// Checkout offers only methods that take no real money.
    PaymentTestOnly,
    /// The only real method is cash on delivery and no delivery that carries a product on sale
    /// collects cash there.
    CashWithoutDelivery,
    /// No delivery is on.
    Delivery,
    /// A delivery is on, but its carrier is not connected or is switched off.
    CarrierOff,
    /// The deliveries that are on do not go to the countries of the market or not in its currency.
    DeliveryElsewhere,
    /// No delivery takes the weight of even the lightest product on sale.
    DeliveryTooHeavy,
    /// The details of the seller are incomplete.
    Company,
    Tax,
    /// A required legal page does not exist.
    LegalPages,
    /// Every required legal page exists; some are not published or not finished.
    LegalPagesDraft,
    Logo,
    /// The shop still has the look every new shop starts with.
    Look,
    Domain,
    /// The shop's own domain does not work yet.
    DomainWaiting,
    TestOrder,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct StepMarket {
    pub id: Uuid,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FirstStep {
    pub kind: StepKind,
    pub need: StepNeed,
    /// Absent once the step is done.
    pub gap: Option<StepGap>,
    /// Where the gap is, when the shop has more than one market.
    pub market: Option<StepMarket>,
    /// The product the gap is about.
    pub product_id: Option<Uuid>,
    /// `bring_products`: where the shop is now.
    pub moving_from: Option<MovingFrom>,
    /// Test order: the address of a market where an order goes through.
    pub shop_url: Option<String>,
}

impl FirstStep {
    fn new(kind: StepKind, gap: Option<StepGap>) -> Self {
        Self {
            kind,
            need: kind.need(),
            gap,
            market: None,
            product_id: None,
            moving_from: None,
            shop_url: None,
        }
    }

    fn in_market(kind: StepKind, gap: Option<StepGap>, market: Option<&StepMarket>) -> Self {
        Self {
            market: gap.and(market.cloned()),
            ..Self::new(kind, gap)
        }
    }
}

struct MarketGaps {
    market: MarketCtx,
    product: Option<StepGap>,
    payment: Option<StepGap>,
    delivery: Option<StepGap>,
    pages_missing: Vec<String>,
}

impl MarketGaps {
    fn count(&self) -> usize {
        let gaps = [self.product, self.payment, self.delivery];
        gaps.iter().flatten().count() + usize::from(!self.pages_missing.is_empty())
    }
}

pub async fn first_steps(
    tx: &mut TenantTx,
    payments: &Payments,
    domains: &DomainConfig,
    urls: &PublicUrls,
) -> Result<Vec<FirstStep>, Error> {
    if has_real_order(tx, payments).await? {
        return Ok(Vec::new());
    }
    let domains = tenancy::domains(tx, domains).await?;
    let markets = storefront::markets(tx, urls).await?;
    let several = markets.len() > 1;
    let is_public = |m: &MarketCtx| {
        let works = |d: &ShopDomain| d.market_id == m.id && d.state == DomainState::Working;
        m.base_url.is_some() && domains.iter().any(works)
    };
    let any_public = markets.iter().any(is_public);
    let profile = tax::get(tx).await?;
    let carriers = accounts::enabled(tx).await?;
    let report = legal::go_live(tx, Utc::now()).await?;
    let failed = |code| report.checks.iter().find(|c| c.code == code && !c.ok);
    let pages_missing = failed(CheckCode::LegalPages).map_or(&[][..], |c| &c.missing);
    let mut candidates = Vec::new();
    for market in markets {
        if is_public(&market) || !any_public {
            let pages = legal::missing_in(pages_missing, &market);
            let gaps = market_gaps(tx, payments, market, profile.as_ref(), &carriers, pages);
            candidates.push(gaps.await?);
        }
    }
    let nearest = candidates
        .into_iter()
        .min_by_key(MarketGaps::count)
        .ok_or_else(|| Error::Internal("a shop without a market".into()))?;
    let market = several.then(|| StepMarket {
        id: nearest.market.id,
        name: nearest.market.name.clone(),
    });
    let market = market.as_ref();

    let company = if failed(CheckCode::LegalEntity).is_some() {
        Some(StepGap::Company)
    } else {
        failed(CheckCode::TaxProfile).map(|_| StepGap::Tax)
    };
    let pages = if nearest.pages_missing.is_empty() {
        None
    } else if legal::nothing_left_to_install(tx, &nearest.pages_missing).await? {
        Some(StepGap::LegalPagesDraft)
    } else {
        Some(StepGap::LegalPages)
    };

    let no_manufacturer = failed(CheckCode::Gpsr).is_some();
    let mut steps = vec![
        product_step(tx, nearest.product, market, no_manufacturer).await?,
        FirstStep::in_market(StepKind::Payment, nearest.payment, market),
        FirstStep::in_market(StepKind::Delivery, nearest.delivery, market),
        FirstStep::new(StepKind::Company, company),
        FirstStep::new(StepKind::LegalPages, pages),
    ];
    let can_sell = any_public && steps.iter().all(|step| step.gap.is_none());
    steps.push(FirstStep::new(StepKind::Brand, brand_gap(tx).await?));
    steps.push(domain_step(&domains, any_public));
    if can_sell {
        let tried = sqlx::query_scalar!(r#"SELECT EXISTS (SELECT FROM orders) AS "any!""#)
            .fetch_one(&mut **tx)
            .await?;
        steps.push(FirstStep {
            shop_url: nearest.market.base_url,
            ..FirstStep::new(StepKind::TestOrder, (!tried).then_some(StepGap::TestOrder))
        });
    }
    Ok(steps)
}

async fn has_real_order(tx: &mut TenantTx, payments: &Payments) -> Result<bool, Error> {
    let orders = sqlx::query!(
        r#"SELECT EXISTS (SELECT FROM orders WHERE payment_method IN ('cod', 'bank_transfer'))
                      AS "real!",
                  EXISTS (SELECT FROM payment_attempts WHERE status = 'succeeded') AS "paid!""#
    )
    .fetch_one(&mut **tx)
    .await?;
    if orders.real || !orders.paid {
        return Ok(orders.real);
    }
    let live_now: Vec<String> = MethodKind::ALL
        .into_iter()
        .filter(|kind| !payments.is_test(*kind))
        .map(|kind| kind.as_str().to_owned())
        .collect();
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT FROM payment_attempts a
                          LEFT JOIN platform.provider_events e
                            ON e.tenant_id = a.tenant_id AND e.provider = a.method
                           AND right(e.detail, 36) = a.id::text AND e.outcome = 'applied'
                          WHERE a.status = 'succeeded'
                            AND coalesce(e.livemode, a.method = ANY($1::text[])))
               AS "real!""#,
        &live_now
    )
    .fetch_one(&mut **tx)
    .await?)
}

async fn lightest_on_sale(
    tx: &mut TenantTx,
    market: &MarketCtx,
) -> Result<Option<VariantData>, Error> {
    const AT_ONCE: usize = 50;
    let priced = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT FROM price_intervals WHERE price_list_id = $1) AS "any!""#,
        market.price_list_id
    )
    .fetch_one(&mut **tx)
    .await?;
    if !priced {
        return Ok(None);
    }
    let active: HashSet<Uuid> =
        sqlx::query_scalar!("SELECT id FROM products WHERE status = 'active'")
            .fetch_all(&mut **tx)
            .await?
            .into_iter()
            .collect();
    let mut products = sqlx::query!(
        r#"SELECT product_id, min(coalesce(weight_g, 0))::bigint AS "weight_g!"
           FROM variants GROUP BY product_id ORDER BY 2, product_id"#
    )
    .fetch_all(&mut **tx)
    .await?;
    products.retain(|p| active.contains(&p.product_id));
    let mut lightest: Option<VariantData> = None;
    for some in products.chunks(AT_ONCE) {
        if lightest
            .as_ref()
            .is_some_and(|v| v.weight_g <= some[0].weight_g)
        {
            break;
        }
        let ids: Vec<Uuid> = some.iter().map(|p| p.product_id).collect();
        lightest = cards::priced_variants_in(tx, market, Utc::now(), &ids)
            .await?
            .into_iter()
            .filter(|v| v.stock.purchasable())
            .chain(lightest)
            .min_by_key(|v| v.weight_g);
    }
    Ok(lightest)
}

async fn market_gaps(
    tx: &mut TenantTx,
    payments: &Payments,
    market: MarketCtx,
    profile: Option<&TaxProfile>,
    carriers: &[ModuleKind],
    pages_missing: Vec<String>,
) -> Result<MarketGaps, Error> {
    let lightest = lightest_on_sale(tx, &market).await?;
    let product = if lightest.is_some() {
        None
    } else if market.price_list_id.is_some() {
        Some(StepGap::ProductNotForSale)
    } else {
        Some(StepGap::PriceList)
    };

    let without_cash = accounts::without_cash(tx).await?;
    let methods: Vec<ShippingMethod> = shipping::list(tx, Some(market.id))
        .await?
        .into_iter()
        .map(|m| m.with_cash_of_contracts(&without_cash))
        .collect();
    let countries = profile.map_or_else(
        || market.country_codes.clone(),
        |p| tax::destinations(p, &market.country_codes),
    );
    let offered: Vec<ShippingMethod> = countries
        .iter()
        .flat_map(|to| {
            methods
                .iter()
                .filter(|m| m.is_offered(carriers, market.currency, Some(to)))
                .map(|m| m.clone().with_cash_in(market.currency, Some(to)))
        })
        .collect();
    let carry: Vec<&ShippingMethod> = offered
        .iter()
        .filter(|m| {
            lightest
                .as_ref()
                .is_none_or(|v| m.quote(v.price.amount_minor, v.weight_g).is_some())
        })
        .collect();
    let delivery = if !carry.is_empty() {
        None
    } else if !offered.is_empty() {
        Some(StepGap::DeliveryTooHeavy)
    } else if !methods.iter().any(|m| m.active) {
        Some(StepGap::Delivery)
    } else if methods
        .iter()
        .any(|m| m.active && m.carrier_is_on(carriers))
    {
        Some(StepGap::DeliveryElsewhere)
    } else {
        Some(StepGap::CarrierOff)
    };
    let takes_cash = delivery.is_some() || carry.iter().any(|m| m.cod_allowed);
    let payment = payment_gap(tx, payments, market.id, takes_cash).await?;
    Ok(MarketGaps {
        market,
        product,
        payment,
        delivery,
        pages_missing,
    })
}

async fn payment_gap(
    tx: &mut TenantTx,
    payments: &Payments,
    market: Uuid,
    takes_cash: bool,
) -> Result<Option<StepGap>, Error> {
    let offered: Vec<MethodKind> = payments::methods(tx, payments, market)
        .await?
        .into_iter()
        .filter(|m| m.enabled && m.available)
        .map(|m| m.kind)
        .collect();
    let real = |kind: &MethodKind| !payments.is_test(*kind);
    Ok(
        if offered
            .iter()
            .any(|k| real(k) && (takes_cash || !k.is_cod()))
        {
            None
        } else if offered.iter().any(real) {
            Some(StepGap::CashWithoutDelivery)
        } else if offered.is_empty() {
            Some(StepGap::Payment)
        } else {
            Some(StepGap::PaymentTestOnly)
        },
    )
}

async fn product_step(
    tx: &mut TenantTx,
    gap: Option<StepGap>,
    market: Option<&StepMarket>,
    without_manufacturer: bool,
) -> Result<FirstStep, Error> {
    let mut step = FirstStep::in_market(StepKind::Product, gap, market);
    match step.gap {
        Some(StepGap::ProductNotForSale) => {
            let newest = sqlx::query!(
                r#"SELECT id, status = 'active' AS "active!" FROM products
                   WHERE status <> 'archived' ORDER BY status = 'active' DESC, id DESC LIMIT 1"#
            )
            .fetch_optional(&mut **tx)
            .await?;
            step.product_id = newest.as_ref().map(|p| p.id);
            if newest.as_ref().is_none_or(|p| !p.active) {
                step.market = None;
                if newest.is_none() {
                    step.moving_from = tenancy::moving_from(tx).await?;
                }
                step.gap = Some(match (newest, step.moving_from) {
                    (Some(_), _) => StepGap::ProductDraft,
                    (None, Some(_)) => StepGap::BringProducts,
                    (None, None) => StepGap::Product,
                });
            }
        }
        None if without_manufacturer => {
            step.gap = Some(StepGap::Manufacturer);
            step.need = StepNeed::Law;
            step.product_id = legal::without_manufacturer(tx, 1)
                .await?
                .first()
                .map(|p| p.0);
        }
        _ => {}
    }
    Ok(step)
}

fn domain_step(domains: &[ShopDomain], any_public: bool) -> FirstStep {
    let mut own = domains.iter().filter(|d| !d.is_platform && !d.unavailable);
    let gap = if own.clone().next().is_none() {
        Some(StepGap::Domain)
    } else {
        let works = own.any(|d| d.state == DomainState::Working);
        (!works).then_some(StepGap::DomainWaiting)
    };
    let step = FirstStep::new(StepKind::Domain, gap);
    if any_public {
        step
    } else {
        FirstStep {
            need: StepNeed::Checkout,
            ..step
        }
    }
}

async fn brand_gap(tx: &mut TenantTx) -> Result<Option<StepGap>, Error> {
    let brand = brand::load(tx).await?;
    if brand.logo_asset_id.is_none() || !brand.logo_in_shop {
        return Ok(Some(StepGap::Logo));
    }
    let untouched = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT FROM theme_active a JOIN theme_revisions r ON r.id = a.revision_id
                          WHERE r.origin = 'default'
                            AND NOT EXISTS (SELECT FROM theme_looks l WHERE l.revision_id = r.id))
               AS "untouched!""#
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(untouched.then_some(StepGap::Look))
}
