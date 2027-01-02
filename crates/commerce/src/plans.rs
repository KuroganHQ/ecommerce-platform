//! What a shop may use and for how long (SHOP-307): the catalog of plans with prices, limits and
//! features, the state of a shop, and the checks that stand before every addition. The admin, the
//! sign-up page, Stripe and the checks all read this file. A limit blocks only the next addition;
//! nothing that exists is ever switched off.

use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{DateTime, Duration, Utc};
use platform::Error;
use platform::db::TenantTx;
use platform::error::PlanRefusal;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

pub const TRIAL_DAYS: i64 = 30;
pub const GRACE_DAYS: i64 = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PaidPlan {
    Launch,
    Grow,
    Scale,
}

impl PaidPlan {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Launch => "launch",
            Self::Grow => "grow",
            Self::Scale => "scale",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        PLANS.iter().map(|p| p.plan).find(|p| p.as_str() == s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub enum BillingCurrency {
    #[serde(rename = "CZK")]
    Czk,
    #[serde(rename = "EUR")]
    Eur,
}

impl BillingCurrency {
    pub const ALL: [Self; 2] = [Self::Czk, Self::Eur];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Czk => "CZK",
            Self::Eur => "EUR",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|c| c.as_str().eq_ignore_ascii_case(s))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BillingInterval {
    Month,
    Year,
}

impl BillingInterval {
    pub const ALL: [Self; 2] = [Self::Month, Self::Year];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Month => "month",
            Self::Year => "year",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|i| i.as_str() == s)
    }
}

/// In minor units, without VAT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct PlanPrice {
    pub month: i64,
    pub year: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct PlanLimits {
    /// Active products; drafts and archived products are free.
    pub products: i64,
    /// People with access, the owner included.
    pub staff: i64,
    pub markets: i64,
    /// Newsletters and automatic marketing emails in a calendar month (UTC).
    pub emails: i64,
    /// Input and output tokens in a calendar month (UTC).
    pub ai_tokens: i64,
    /// A/B tests started in a calendar month (UTC); absent: as many as the shop likes.
    pub experiments: Option<i64>,
    /// Changing the code of the theme, here or in a GitHub repository.
    pub theme_code: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[schema(as = PlanOffer)]
pub struct Plan {
    pub plan: PaidPlan,
    pub czk: PlanPrice,
    pub eur: PlanPrice,
    pub limits: PlanLimits,
}

pub const PLANS: [Plan; 3] = [
    Plan {
        plan: PaidPlan::Launch,
        czk: PlanPrice {
            month: 59_000,
            year: 590_000,
        },
        eur: PlanPrice {
            month: 2_400,
            year: 24_000,
        },
        limits: PlanLimits {
            products: 1_000,
            staff: 3,
            markets: 3,
            emails: 5_000,
            ai_tokens: 2_000_000,
            experiments: Some(2),
            theme_code: false,
        },
    },
    Plan {
        plan: PaidPlan::Grow,
        czk: PlanPrice {
            month: 119_000,
            year: 1_190_000,
        },
        eur: PlanPrice {
            month: 4_900,
            year: 49_000,
        },
        limits: PlanLimits {
            products: 10_000,
            staff: 10,
            markets: 10,
            emails: 25_000,
            ai_tokens: 8_000_000,
            experiments: None,
            theme_code: true,
        },
    },
    Plan {
        plan: PaidPlan::Scale,
        czk: PlanPrice {
            month: 239_000,
            year: 2_390_000,
        },
        eur: PlanPrice {
            month: 9_900,
            year: 99_000,
        },
        limits: PlanLimits {
            products: 25_000,
            staff: 25,
            markets: 25,
            emails: 100_000,
            ai_tokens: 20_000_000,
            experiments: None,
            theme_code: true,
        },
    },
];

pub const TRIAL: PlanLimits = PlanLimits {
    products: 10_000,
    staff: 10,
    markets: 10,
    emails: 200,
    ai_tokens: 2_000_000,
    experiments: None,
    theme_code: true,
};

impl Plan {
    pub fn of(plan: PaidPlan) -> &'static Self {
        &PLANS[plan as usize]
    }

    pub fn price(&self, currency: BillingCurrency, interval: BillingInterval) -> i64 {
        let price = match currency {
            BillingCurrency::Czk => self.czk,
            BillingCurrency::Eur => self.eur,
        };
        match interval {
            BillingInterval::Month => price.month,
            BillingInterval::Year => price.year,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Products,
    Staff,
    Markets,
    Emails,
    Experiments,
}

impl Limit {
    fn as_str(self) -> &'static str {
        match self {
            Self::Products => "products",
            Self::Staff => "staff",
            Self::Markets => "markets",
            Self::Emails => "emails",
            Self::Experiments => "experiments",
        }
    }

    fn of(self, limits: &PlanLimits) -> i64 {
        match self {
            Self::Products => limits.products,
            Self::Staff => limits.staff,
            Self::Markets => limits.markets,
            Self::Emails => limits.emails,
            Self::Experiments => limits.experiments.unwrap_or(i64::MAX),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    ThemeCode,
}

impl Feature {
    fn as_str(self) -> &'static str {
        match self {
            Self::ThemeCode => "theme_code",
        }
    }

    fn of(self, limits: &PlanLimits) -> bool {
        match self {
            Self::ThemeCode => limits.theme_code,
        }
    }
}

pub const ENTITLED: &[&str] = &["trialing", "active", "past_due"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ShopState {
    /// Created by the platform: no limits and no trial.
    Managed,
    Trial {
        /// Absent when this installation has no billing: the trial never ends.
        ends_at: Option<DateTime<Utc>>,
    },
    Subscribed {
        plan: PaidPlan,
    },
    /// Without a subscription the shop sells on until `closes_at`.
    Grace {
        closes_at: DateTime<Utc>,
    },
    Closed {
        closed_at: DateTime<Utc>,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Standing {
    pub trial_ends_at: Option<DateTime<Utc>>,
    pub subscription: Option<(String, PaidPlan)>,
    pub lapsed_at: Option<DateTime<Utc>>,
}

pub fn shop_state(s: &Standing, billing_on: bool, now: DateTime<Utc>) -> ShopState {
    let Some(trial_ends_at) = s.trial_ends_at else {
        return ShopState::Managed;
    };
    if let Some((status, plan)) = &s.subscription
        && ENTITLED.contains(&status.as_str())
    {
        return ShopState::Subscribed { plan: *plan };
    }
    if !billing_on {
        return ShopState::Trial { ends_at: None };
    }
    if now < trial_ends_at {
        return ShopState::Trial {
            ends_at: Some(trial_ends_at),
        };
    }
    let since = s
        .lapsed_at
        .map_or(trial_ends_at, |lapsed| lapsed.max(trial_ends_at));
    let closes_at = since + Duration::days(GRACE_DAYS);
    if now < closes_at {
        ShopState::Grace { closes_at }
    } else {
        ShopState::Closed {
            closed_at: closes_at,
        }
    }
}

impl ShopState {
    pub fn closes_at(&self) -> Option<DateTime<Utc>> {
        match *self {
            Self::Trial { ends_at } => ends_at.map(|end| end + Duration::days(GRACE_DAYS)),
            Self::Grace { closes_at } => Some(closes_at),
            Self::Closed { closed_at } => Some(closed_at),
            Self::Managed | Self::Subscribed { .. } => None,
        }
    }

    pub fn is_closed(&self) -> bool {
        matches!(self, Self::Closed { .. })
    }

    pub fn limits(&self) -> Option<&'static PlanLimits> {
        match self {
            Self::Managed => None,
            Self::Trial { .. } => Some(&TRIAL),
            Self::Subscribed { plan } => Some(&Plan::of(*plan).limits),
            Self::Grace { .. } | Self::Closed { .. } => Some(&Plan::of(PaidPlan::Launch).limits),
        }
    }
}

static BILLING_ON: AtomicBool = AtomicBool::new(false);

pub fn set_billing_on(on: bool) {
    BILLING_ON.store(on, Ordering::Relaxed);
}

pub async fn state(db: &mut PgConnection, tenant_id: Uuid) -> Result<ShopState, Error> {
    let r = sqlx::query!(
        r#"SELECT t.trial_ends_at, t.lapsed_at, s.status AS "status?", s.plan AS "plan?"
           FROM platform.tenants t LEFT JOIN platform.subscriptions s ON s.tenant_id = t.id
           WHERE t.id = $1"#,
        tenant_id
    )
    .fetch_optional(db)
    .await?
    .ok_or(Error::NotFound)?;
    let standing = Standing {
        trial_ends_at: r.trial_ends_at,
        subscription: r.status.zip(r.plan.as_deref().and_then(PaidPlan::parse)),
        lapsed_at: r.lapsed_at,
    };
    Ok(shop_state(
        &standing,
        BILLING_ON.load(Ordering::Relaxed),
        Utc::now(),
    ))
}

pub async fn is_closed(tx: &mut TenantTx) -> Result<bool, Error> {
    let tenant_id = tx.tenant_id();
    Ok(state(tx, tenant_id).await?.is_closed())
}

pub async fn ensure_open(tx: &mut TenantTx) -> Result<(), Error> {
    if is_closed(tx).await? {
        return Err(Error::Conflict {
            code: "shop_closed",
            detail: "the shop is closed and takes no new orders".into(),
        });
    }
    Ok(())
}

pub async fn limits(tx: &mut TenantTx) -> Result<Option<&'static PlanLimits>, Error> {
    let tenant_id = tx.tenant_id();
    Ok(state(tx, tenant_id).await?.limits())
}

async fn lock(tx: &mut TenantTx, limit: Limit) -> Result<(), Error> {
    if limit == Limit::Products {
        crate::pricing::intervals::lock(tx).await?;
    }
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('plan:' || $1 || ':' || $2::uuid::text, 0))",
        limit.as_str(),
        tx.tenant_id()
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn room(tx: &mut TenantTx, limit: Limit) -> Result<Option<(i64, i64)>, Error> {
    let Some(limits) = limits(tx).await? else {
        return Ok(None);
    };
    lock(tx, limit).await?;
    Ok(Some((used(tx, limit).await?, limit.of(limits))))
}

pub async fn ensure_room(tx: &mut TenantTx, limit: Limit) -> Result<(), Error> {
    match room(tx, limit).await? {
        Some((used, allowed)) if used >= allowed => Err(reached(limit, used, allowed, 1)),
        _ => Ok(()),
    }
}

pub async fn has_room(tx: &mut TenantTx, limit: Limit) -> Result<bool, Error> {
    Ok(room(tx, limit)
        .await?
        .is_none_or(|(used, allowed)| used < allowed))
}

pub async fn room_left(tx: &mut TenantTx, limit: Limit) -> Result<Option<i64>, Error> {
    let Some(limits) = limits(tx).await? else {
        return Ok(None);
    };
    Ok(Some(limit.of(limits) - used(tx, limit).await?))
}

fn reached(limit: Limit, used: i64, allowed: i64, needed: i64) -> Error {
    let plan = PLANS
        .iter()
        .find(|p| limit.of(&p.limits) >= used + needed)
        .map(|p| p.plan.as_str().to_owned());
    Error::PlanLimit(Box::new(PlanRefusal {
        what: limit.as_str().to_owned(),
        used: Some(used),
        allowed: Some(allowed),
        needed: Some(needed),
        plan,
    }))
}

pub async fn ensure_feature(tx: &mut TenantTx, feature: Feature) -> Result<(), Error> {
    if limits(tx).await?.is_none_or(|l| feature.of(l)) {
        return Ok(());
    }
    Err(Error::PlanFeature(Box::new(PlanRefusal {
        what: feature.as_str().to_owned(),
        used: None,
        allowed: None,
        needed: None,
        plan: PLANS
            .iter()
            .find(|p| feature.of(&p.limits))
            .map(|p| p.plan.as_str().to_owned()),
    })))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooManyEmails {
    pub needs: i64,
    pub left: i64,
    used: i64,
    allowed: i64,
}

impl From<TooManyEmails> for Error {
    fn from(e: TooManyEmails) -> Self {
        reached(Limit::Emails, e.used, e.allowed, e.needs)
    }
}

pub async fn emails_fit(
    tx: &mut TenantTx,
    campaign: Uuid,
    needs: i64,
    starts_at: DateTime<Utc>,
) -> Result<Result<(), TooManyEmails>, Error> {
    let Some(limits) = limits(tx).await? else {
        return Ok(Ok(()));
    };
    let allowed = limits.emails;
    lock(tx, Limit::Emails).await?;
    let used = if month_start(starts_at) == month_start(Utc::now()) {
        emails_taken(tx, Some(campaign)).await?
    } else {
        0
    };
    if used + needs <= allowed {
        return Ok(Ok(()));
    }
    Ok(Err(TooManyEmails {
        needs,
        left: (allowed - used).max(0),
        used,
        allowed,
    }))
}

pub use crate::ai::month_start;

async fn emails_taken(tx: &mut TenantTx, admitting: Option<Uuid>) -> Result<i64, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT (SELECT count(*) FROM email_messages
                   WHERE created_at >= $1 AND template IN
                       ('campaign', 'abandoned_cart', 'review_invite', 'watch_confirm', 'watch_alert'))
                + coalesce((SELECT sum(greatest(c.audience
                       - (SELECT count(*) FROM campaign_sends x JOIN subscribers s ON s.id = x.subscriber_id
                          WHERE x.campaign_id = c.id AND x.status = 'sent'
                            AND greatest(s.created_at, s.confirmed_at) <= c.started_at), 0))
                   FROM campaigns c
                   WHERE $2::uuid IS NOT NULL AND c.status = 'sending' AND c.id <> $2), 0)::bigint AS "n!""#,
        month_start(Utc::now()),
        admitting
    )
    .fetch_one(&mut **tx)
    .await?)
}

async fn used(tx: &mut TenantTx, limit: Limit) -> Result<i64, Error> {
    Ok(match limit {
        Limit::Products => {
            sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM products WHERE status = 'active'"#)
                .fetch_one(&mut **tx)
                .await?
        }
        Limit::Staff => {
            sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM staff_members"#)
                .fetch_one(&mut **tx)
                .await?
        }
        Limit::Markets => {
            sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM markets"#)
                .fetch_one(&mut **tx)
                .await?
        }
        Limit::Emails => emails_taken(tx, None).await?,
        Limit::Experiments => {
            sqlx::query_scalar!(
                r#"SELECT count(*) AS "n!" FROM experiments WHERE started_at >= $1"#,
                month_start(Utc::now())
            )
            .fetch_one(&mut **tx)
            .await?
        }
    })
}

/// What the shop uses of each limit now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct PlanUsage {
    pub products: i64,
    pub staff: i64,
    pub markets: i64,
    pub emails: i64,
    pub ai_tokens: i64,
    /// A/B tests started this month.
    pub experiments: i64,
    /// The theme is kept in a GitHub repository.
    pub theme_code: bool,
}

pub async fn usage(tx: &mut TenantTx) -> Result<PlanUsage, Error> {
    let theme_code =
        sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM theme_github_connections) AS "n!""#)
            .fetch_one(&mut **tx)
            .await?;
    Ok(PlanUsage {
        products: used(tx, Limit::Products).await?,
        staff: used(tx, Limit::Staff).await?,
        markets: used(tx, Limit::Markets).await?,
        emails: used(tx, Limit::Emails).await?,
        ai_tokens: crate::ai::tokens_used(tx).await?,
        experiments: used(tx, Limit::Experiments).await?,
        theme_code,
    })
}

pub fn smallest_fitting(u: &PlanUsage) -> Option<PaidPlan> {
    PLANS
        .iter()
        .find(|p| {
            let l = &p.limits;
            u.products <= l.products
                && u.staff <= l.staff
                && u.markets <= l.markets
                && u.emails <= l.emails
                && u.ai_tokens <= l.ai_tokens
                && l.experiments.is_none_or(|most| u.experiments <= most)
                && (l.theme_code || !u.theme_code)
        })
        .map(|p| p.plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(n: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap() + Duration::days(n)
    }

    fn standing(subscription: Option<&str>, lapsed: Option<i64>) -> Standing {
        Standing {
            trial_ends_at: Some(day(30)),
            subscription: subscription.map(|s| (s.to_owned(), PaidPlan::Grow)),
            lapsed_at: lapsed.map(day),
        }
    }

    #[test]
    fn plans_stand_in_the_order_of_the_enum() {
        for p in &PLANS {
            assert_eq!(Plan::of(p.plan).plan, p.plan);
            assert_eq!(PaidPlan::parse(p.plan.as_str()), Some(p.plan));
        }
        assert_eq!(PaidPlan::parse("standard"), None);
    }

    #[test]
    fn a_trial_ends_then_grace_then_the_shop_is_closed() {
        let s = standing(None, None);
        let at = |n| shop_state(&s, true, day(n));
        let ends_at = Some(day(30));
        assert_eq!(at(0), ShopState::Trial { ends_at });
        assert_eq!(at(29), ShopState::Trial { ends_at });
        assert_eq!(at(30), ShopState::Grace { closes_at: day(44) });
        assert_eq!(at(43), ShopState::Grace { closes_at: day(44) });
        assert_eq!(at(44), ShopState::Closed { closed_at: day(44) });
    }

    #[test]
    fn the_moment_of_closing_is_known_from_the_first_day() {
        let trial = standing(None, None);
        for n in [0, 30, 43, 44, 90] {
            let state = shop_state(&trial, true, day(n));
            assert_eq!(state.closes_at(), Some(day(44)), "day {n}");
            assert_eq!(state.is_closed(), n >= 44, "day {n}");
        }
        let paid = shop_state(&standing(Some("active"), None), true, day(90));
        let managed = shop_state(&Standing::default(), true, day(90));
        let unbilled = shop_state(&trial, false, day(90));
        for state in [paid, managed, unbilled] {
            assert_eq!((state.closes_at(), state.is_closed()), (None, false));
        }
    }

    #[test]
    fn without_billing_a_trial_never_ends_and_a_paid_plan_stays() {
        let forever = ShopState::Trial { ends_at: None };
        assert_eq!(shop_state(&standing(None, None), false, day(400)), forever);
        let ended = standing(Some("canceled"), Some(40));
        assert_eq!(shop_state(&ended, false, day(400)), forever);
        let plan = PaidPlan::Grow;
        let paid = standing(Some("active"), None);
        assert_eq!(
            shop_state(&paid, false, day(400)),
            ShopState::Subscribed { plan }
        );
    }

    #[test]
    fn a_shop_of_the_platform_has_no_limits() {
        for on in [true, false] {
            let state = shop_state(&Standing::default(), on, day(400));
            assert_eq!(state, ShopState::Managed);
            assert_eq!(state.limits(), None);
        }
    }

    #[test]
    fn a_subscription_counts_while_stripe_collects() {
        let plan = PaidPlan::Grow;
        for status in ["trialing", "active", "past_due"] {
            let s = standing(Some(status), None);
            for n in [10, 400] {
                let state = shop_state(&s, true, day(n));
                assert_eq!(state, ShopState::Subscribed { plan }, "{status}");
            }
        }
        for status in ["canceled", "unpaid", "paused"] {
            let s = standing(Some(status), Some(100));
            let at = |n| shop_state(&s, true, day(n));
            let closes_at = day(114);
            assert_eq!(at(113), ShopState::Grace { closes_at }, "{status}");
            assert_eq!(
                at(114),
                ShopState::Closed {
                    closed_at: closes_at
                },
                "{status}"
            );
        }
    }

    #[test]
    fn a_first_payment_that_never_arrived_changes_nothing() {
        for status in ["incomplete", "incomplete_expired"] {
            let s = standing(Some(status), None);
            let ends_at = Some(day(30));
            assert_eq!(shop_state(&s, true, day(5)), ShopState::Trial { ends_at });
            let closes_at = day(44);
            assert_eq!(
                shop_state(&s, true, day(31)),
                ShopState::Grace { closes_at }
            );
        }
    }

    #[test]
    fn an_early_cancellation_keeps_the_rest_of_the_trial() {
        let s = standing(Some("canceled"), Some(5));
        let ends_at = Some(day(30));
        assert_eq!(shop_state(&s, true, day(6)), ShopState::Trial { ends_at });
        let closes_at = day(44);
        assert_eq!(
            shop_state(&s, true, day(31)),
            ShopState::Grace { closes_at }
        );
    }

    #[test]
    fn grace_and_closed_have_the_limits_of_launch() {
        let launch = Some(&PLANS[0].limits);
        let closes_at = day(1);
        assert_eq!(ShopState::Grace { closes_at }.limits(), launch);
        let closed_at = day(1);
        assert_eq!(ShopState::Closed { closed_at }.limits(), launch);
    }

    #[test]
    fn a_refusal_names_the_smallest_plan_that_fits() {
        let named = |used, needed| match reached(Limit::Products, used, 1_000, needed) {
            Error::PlanLimit(r) => r.plan,
            other => panic!("{other:?}"),
        };
        assert_eq!(named(1_000, 1).as_deref(), Some("grow"));
        assert_eq!(named(10_000, 1).as_deref(), Some("scale"));
        assert_eq!(named(25_000, 1), None);
        assert_eq!(named(999, 1).as_deref(), Some("launch"));
    }

    #[test]
    fn the_marked_plan_holds_everything_the_shop_uses() {
        let small = PlanUsage {
            products: 1_000,
            staff: 3,
            markets: 3,
            emails: 0,
            ai_tokens: 0,
            experiments: 2,
            theme_code: false,
        };
        assert_eq!(smallest_fitting(&small), Some(PaidPlan::Launch));
        let testing = PlanUsage {
            experiments: 3,
            ..small
        };
        assert_eq!(smallest_fitting(&testing), Some(PaidPlan::Grow));
        let many = PlanUsage { staff: 11, ..small };
        assert_eq!(smallest_fitting(&many), Some(PaidPlan::Scale));
        let more = PlanUsage { staff: 26, ..small };
        assert_eq!(smallest_fitting(&more), None);
    }
}
