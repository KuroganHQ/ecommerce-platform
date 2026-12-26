use chrono::Utc;
use platform::Error;
use platform::config::DomainConfig;
use platform::db::TenantTx;
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::brand;
use crate::content::legal::{self, CheckCode};
use crate::money::Currency;
use crate::payments::{self, MethodKind, Payments};
use crate::shipping;
use crate::tenancy::{self, DomainState};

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
    /// The products are drafts.
    ProductDraft,
    /// No active product has a price in the market and something to sell.
    ProductNotForSale,
    /// An active product does not name its manufacturer (GPSR).
    Manufacturer,
    /// Checkout offers no way to pay.
    Payment,
    /// Checkout offers only methods that take no real money.
    PaymentTestOnly,
    /// The only real method is cash on delivery and no offered delivery takes cash.
    CashWithoutDelivery,
    /// No delivery is on.
    Delivery,
    /// A delivery is on, but its carrier is not connected or is switched off.
    CarrierOff,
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
}

impl FirstStep {
    fn new(kind: StepKind, gap: Option<StepGap>) -> Self {
        Self {
            kind,
            need: kind.need(),
            gap,
            market: None,
            product_id: None,
        }
    }

    fn in_market(kind: StepKind, gap: Option<(StepGap, Option<StepMarket>)>) -> Self {
        let (gap, market) = gap.unzip();
        Self {
            market: market.flatten(),
            ..Self::new(kind, gap)
        }
    }
}

pub async fn first_steps(
    tx: &mut TenantTx,
    payments: &Payments,
    domains: &DomainConfig,
) -> Result<Vec<FirstStep>, Error> {
    let test: Vec<&str> = MethodKind::ALL
        .into_iter()
        .filter(|kind| payments.is_test(*kind))
        .map(MethodKind::as_str)
        .collect();
    let orders = sqlx::query!(
        r#"SELECT EXISTS (SELECT FROM orders WHERE payment_method <> ALL($1::text[])) AS "real!",
                  EXISTS (SELECT FROM orders) AS "any!""#,
        &test as &[&str]
    )
    .fetch_one(&mut **tx)
    .await?;
    if orders.real {
        return Ok(Vec::new());
    }

    let markets = sqlx::query!(
        r#"SELECT m.id, m.name, m.currency, m.price_list_id IS NOT NULL AS "priced!",
                  EXISTS (SELECT FROM products p
                              JOIN variants v ON v.product_id = p.id
                              JOIN price_intervals i ON i.variant_id = v.id
                              LEFT JOIN inventory_levels l ON l.variant_id = v.id
                          WHERE p.status = 'active' AND i.price_list_id = m.price_list_id
                            AND i.valid_from <= now()
                            AND (i.valid_to IS NULL OR i.valid_to > now())
                            AND (NOT coalesce(l.track, true) OR coalesce(l.allow_backorder, false)
                                 OR coalesce(l.on_hand - l.reserved, 0) > 0)) AS "sells!"
           FROM markets m ORDER BY m.is_default DESC, m.code"#
    )
    .fetch_all(&mut **tx)
    .await?;
    let several = markets.len() > 1;
    let mut product = None;
    let mut payment = None;
    let mut delivery = None;
    for m in markets {
        let market = several.then_some(StepMarket {
            id: m.id,
            name: m.name,
        });
        if product.is_none() && !m.sells {
            let gap = if m.priced {
                StepGap::ProductNotForSale
            } else {
                StepGap::PriceList
            };
            product = Some((gap, market.clone()));
        }
        let methods = shipping::list(tx, Some(m.id)).await?;
        let offered = match Currency::parse(&m.currency) {
            Some(currency) => shipping::offered_in(tx, m.id, currency, None).await?,
            None => Vec::new(),
        };
        if delivery.is_none() && offered.is_empty() {
            let gap = if methods.iter().any(|s| s.active) {
                StepGap::CarrierOff
            } else {
                StepGap::Delivery
            };
            delivery = Some((gap, market.clone()));
        }
        if payment.is_none() {
            let takes_cash = offered.iter().any(|s| s.cod_allowed);
            payment = payment_gap(tx, payments, m.id, takes_cash)
                .await?
                .map(|gap| (gap, market));
        }
    }

    let report = legal::go_live(tx, Utc::now()).await?;
    let failed = |code| report.checks.iter().find(|c| c.code == code && !c.ok);
    let company = if failed(CheckCode::LegalEntity).is_some() {
        Some(StepGap::Company)
    } else {
        failed(CheckCode::TaxProfile).map(|_| StepGap::Tax)
    };
    let pages = match failed(CheckCode::LegalPages) {
        Some(check) if legal::nothing_left_to_install(tx, &check.missing).await? => {
            Some(StepGap::LegalPagesDraft)
        }
        check => check.map(|_| StepGap::LegalPages),
    };

    let mut steps = vec![
        product_step(tx, product, failed(CheckCode::Gpsr).is_some()).await?,
        FirstStep::in_market(StepKind::Payment, payment),
        FirstStep::in_market(StepKind::Delivery, delivery),
        FirstStep::new(StepKind::Company, company),
        FirstStep::new(StepKind::LegalPages, pages),
    ];
    let can_sell = steps.iter().all(|step| step.gap.is_none());
    steps.push(FirstStep::new(StepKind::Brand, brand_gap(tx).await?));
    let own_domains: Vec<_> = tenancy::domains(tx, domains)
        .await?
        .into_iter()
        .filter(|d| !d.is_platform && !d.unavailable)
        .collect();
    let domain = if own_domains.is_empty() {
        Some(StepGap::Domain)
    } else {
        let works = own_domains.iter().any(|d| d.state == DomainState::Working);
        (!works).then_some(StepGap::DomainWaiting)
    };
    steps.push(FirstStep::new(StepKind::Domain, domain));
    if can_sell {
        let gap = (!orders.any).then_some(StepGap::TestOrder);
        steps.push(FirstStep::new(StepKind::TestOrder, gap));
    }
    Ok(steps)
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
    gap: Option<(StepGap, Option<StepMarket>)>,
    without_manufacturer: bool,
) -> Result<FirstStep, Error> {
    let mut step = FirstStep::in_market(StepKind::Product, gap);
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
                step.gap = Some(if newest.is_some() {
                    StepGap::ProductDraft
                } else {
                    StepGap::Product
                });
            }
        }
        None if without_manufacturer => {
            step.gap = Some(StepGap::Manufacturer);
            step.product_id = legal::without_manufacturer(tx, 1)
                .await?
                .first()
                .map(|p| p.0);
        }
        _ => {}
    }
    Ok(step)
}

async fn brand_gap(tx: &mut TenantTx) -> Result<Option<StepGap>, Error> {
    let brand = brand::load(tx).await?;
    if brand.logo_asset_id.is_none() || !brand.logo_in_shop {
        return Ok(Some(StepGap::Logo));
    }
    let untouched = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT FROM theme_active a JOIN theme_revisions r ON r.id = a.revision_id
                          WHERE r.origin = 'default') AS "untouched!""#
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(untouched.then_some(StepGap::Look))
}
