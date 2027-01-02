//! Paying for a plan (SHOP-45, SHOP-307): Stripe Checkout and the customer portal on the
//! platform's own Stripe account. Stripe is the source of truth: [`reconcile`] reads the Checkout
//! session and the subscription and writes what it found. The webhook, the return from Stripe and
//! a periodic sweep all call it, so an event that got lost or came late changes nothing. The
//! tenant comes from our `stripe_customer_id` mapping, never from event metadata.

use chrono::{DateTime, Duration, Utc};
use platform::Error;
use platform::config::BillingConfig;
use platform::db::tenant_tx;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::payments::events::{Processed, finish};
use crate::payments::stripe::{self, Stripe};
use crate::plans::{
    self, BillingCurrency, BillingInterval, ENTITLED, PLANS, PaidPlan, Plan, PlanLimits, PlanUsage,
    ShopState,
};

pub const EVENT_JOB: &str = "billing.stripe_event";
pub const SWEEP_JOB: &str = "billing.sweep";

/// Stripe can still collect for these, so no second subscription is sold.
const OPEN: &[&str] = &["trialing", "active", "past_due", "unpaid", "paused"];
const FINAL: &[&str] = &["canceled", "incomplete_expired"];

/// Stripe takes a `trial_end` at least 48 hours ahead; one hour is for its clock and the time the
/// person spends on the page.
const MIN_TRIAL_END: Duration = Duration::hours(49);

/// Marks our portal configurations at Stripe, with the currency.
const PORTAL_MARK: &str = "commerce_plans";

#[derive(Clone)]
pub struct Billing {
    stripe: Stripe,
    automatic_tax: bool,
}

impl Billing {
    pub fn new(stripe: Option<&Stripe>, cfg: &BillingConfig) -> Option<Self> {
        let secret = cfg.webhook_secret.as_deref()?;
        let stripe = stripe?.with_webhook_secret(secret);
        Some(Self {
            stripe: match &cfg.mock_url {
                Some(url) if stripe.simulator() => stripe.with_api(url),
                _ => stripe,
            },
            automatic_tax: cfg.automatic_tax,
        })
    }

    async fn get(&self, path: &str) -> Result<Value, Error> {
        self.stripe.call(Method::GET, path, None, None, &[]).await
    }

    async fn post(&self, path: &str, form: &[(&str, &str)]) -> Result<Value, Error> {
        let form: Vec<_> = form
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        self.stripe
            .call(Method::POST, path, None, None, &form)
            .await
    }
}

fn lookup_key(plan: PaidPlan, interval: BillingInterval, currency: BillingCurrency) -> String {
    let currency = currency.as_str().to_ascii_lowercase();
    format!("{}_{}_{currency}", plan.as_str(), interval.as_str())
}

fn listed(v: &Value) -> &[Value] {
    v.get("data").and_then(Value::as_array).map_or(&[], |d| d)
}

fn text<'a>(v: &'a Value, pointer: &str) -> Option<&'a str> {
    v.pointer(pointer).and_then(Value::as_str)
}

fn billing_page(admin_origin: &str, tenant_id: Uuid) -> String {
    format!("{admin_origin}/billing?shop={tenant_id}")
}

fn not_configured() -> Error {
    Error::NotConfigured {
        code: "billing_not_configured",
    }
}

/// `api admin sync-plans` has not run against this Stripe account.
fn not_synced() -> Error {
    Error::NotConfigured {
        code: "plans_not_synced",
    }
}

// ---------------------------------------------------------------------------------------
// What the admin shows

#[derive(Debug, Serialize, ToSchema)]
#[schema(as = ShopSubscription)]
pub struct Subscription {
    pub plan: PaidPlan,
    /// Stripe's status (`trialing`, `active`, `past_due`, `unpaid`, `canceled`, ...).
    pub status: String,
    /// The price of this subscription without VAT; it can differ from today's offer.
    pub amount_minor: Option<i64>,
    pub currency: Option<BillingCurrency>,
    pub interval: Option<BillingInterval>,
    /// When it renews, or ends when `cancel_at_period_end`.
    pub current_period_end: Option<DateTime<Utc>>,
    pub cancel_at_period_end: bool,
    /// It still exists at Stripe: changes, cards and cancelling go through the portal, and
    /// checkout answers `409 subscription_exists`.
    pub open: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BillingOverview {
    /// `false`: this installation sells no plans; checkout and portal answer 503.
    pub configured: bool,
    pub shop: ShopState,
    pub subscription: Option<Subscription>,
    /// Checkout was opened and Stripe has not said yet how it ended.
    pub checkout_open: bool,
    /// When the first payment would be taken if the shop subscribed now; absent: at once.
    pub first_payment_at: Option<DateTime<Utc>>,
    /// Absent without limits.
    pub limits: Option<PlanLimits>,
    pub usage: PlanUsage,
    /// The plans on offer, smallest first.
    pub plans: Vec<Plan>,
    /// The smallest plan that holds what the shop uses now.
    pub fits: Option<PaidPlan>,
    /// What the shop most likely pays in.
    pub currency: BillingCurrency,
}

pub async fn overview(
    db: &PgPool,
    billing: Option<&Billing>,
    tenant_id: Uuid,
) -> Result<BillingOverview, Error> {
    let mut tx = tenant_tx(db, tenant_id).await?;
    let shop = plans::state(&mut tx, tenant_id).await?;
    let usage = plans::usage(&mut tx).await?;
    let currency = currency_of(&mut tx).await?;
    let row = sqlx::query!(
        "SELECT status, plan, amount_minor, currency, billing_interval, current_period_end,
                cancel_at_period_end, checkout_session_id
         FROM platform.subscriptions WHERE tenant_id = $1",
        tenant_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let checkout_open = row
        .as_ref()
        .is_some_and(|r| r.checkout_session_id.is_some());
    let subscription = row.and_then(|r| {
        let status = r.status?;
        let open = OPEN.contains(&status.as_str());
        Some(Subscription {
            plan: r.plan.as_deref().and_then(PaidPlan::parse)?,
            amount_minor: r.amount_minor,
            currency: r.currency.as_deref().and_then(BillingCurrency::parse),
            interval: r
                .billing_interval
                .as_deref()
                .and_then(BillingInterval::parse),
            current_period_end: r.current_period_end.filter(|_| open),
            cancel_at_period_end: r.cancel_at_period_end,
            open,
            status,
        })
    });
    Ok(BillingOverview {
        configured: billing.is_some(),
        first_payment_at: FirstPayment::of(&shop, Utc::now()).at(Utc::now()),
        limits: shop.limits().copied(),
        shop,
        subscription,
        checkout_open,
        fits: plans::smallest_fitting(&usage),
        usage,
        plans: PLANS.to_vec(),
        currency,
    })
}

/// CZK for a Czech company, or for a Czech shop that has not said whose it is; EUR for the rest.
async fn currency_of(tx: &mut platform::db::TenantTx) -> Result<BillingCurrency, Error> {
    let company = crate::content::legal::entity(tx).await?.entity.country;
    let czech = if company.is_empty() {
        sqlx::query_scalar!(
            r#"SELECT coalesce(bool_or('CZ' = ANY(country_codes)), false) AS "czech!"
               FROM markets WHERE is_default"#
        )
        .fetch_one(&mut **tx)
        .await?
    } else {
        company == "CZ"
    };
    Ok(if czech {
        BillingCurrency::Czk
    } else {
        BillingCurrency::Eur
    })
}

/// The paid time starts when the trial ends, so paying early costs no day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FirstPayment {
    Now,
    At(DateTime<Utc>),
    AfterDays(i64),
}

impl FirstPayment {
    fn of(shop: &ShopState, now: DateTime<Utc>) -> Self {
        let ShopState::Trial {
            ends_at: Some(ends_at),
        } = *shop
        else {
            return Self::Now;
        };
        let left = ends_at - now;
        if left >= MIN_TRIAL_END {
            Self::At(ends_at)
        } else if left > Duration::days(1) {
            Self::AfterDays(2)
        } else {
            Self::AfterDays(1)
        }
    }

    fn at(self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match self {
            Self::Now => None,
            Self::At(at) => Some(at),
            Self::AfterDays(days) => Some(now + Duration::days(days)),
        }
    }
}

// ---------------------------------------------------------------------------------------
// Checkout and portal

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanChoice {
    pub plan: PaidPlan,
    pub interval: BillingInterval,
    pub currency: BillingCurrency,
}

pub async fn checkout(
    db: &PgPool,
    billing: Option<&Billing>,
    tenant_id: Uuid,
    owner_email: &str,
    choice: &PlanChoice,
    admin_origin: &str,
) -> Result<String, Error> {
    let billing = billing.ok_or_else(not_configured)?;
    if plans::state(&mut *db.acquire().await?, tenant_id).await? == ShopState::Managed {
        return Err(Error::Conflict {
            code: "plan_not_needed",
            detail: "this shop has no limits and pays no plan".into(),
        });
    }
    let customer = customer(db, billing, tenant_id, owner_email).await?;
    let mut tx = db.begin().await?;
    reconcile(&mut tx, billing, tenant_id, None).await?;
    let stored = Stored::lock(&mut tx, tenant_id).await?;
    if stored.is_open() {
        tx.commit().await?;
        return Err(Error::Conflict {
            code: "subscription_exists",
            detail: "the store already has a subscription; manage it in the billing portal".into(),
        });
    }
    if let Some(waiting) = &stored.session {
        let path = format!("/v1/checkout/sessions/{waiting}/expire");
        billing.post(&path, &[]).await?;
    }
    let key = lookup_key(choice.plan, choice.interval, choice.currency);
    let found = billing
        .get(&format!("/v1/prices?active=true&lookup_keys[]={key}"))
        .await?;
    let price = listed(&found)
        .first()
        .and_then(|p| text(p, "/id"))
        .ok_or_else(not_synced)?;
    let shop = plans::state(&mut tx, tenant_id).await?;
    let back = billing_page(admin_origin, tenant_id);
    let done = format!("{back}&checkout=done");
    let tenant = tenant_id.to_string();
    let tax = billing.automatic_tax.to_string();
    let mut form = vec![
        ("mode", "subscription"),
        ("customer", customer.as_str()),
        ("line_items[0][price]", price),
        ("line_items[0][quantity]", "1"),
        ("client_reference_id", &tenant),
        ("billing_address_collection", "required"),
        ("tax_id_collection[enabled]", "true"),
        ("customer_update[name]", "auto"),
        ("customer_update[address]", "auto"),
        ("automatic_tax[enabled]", &tax),
        ("success_url", &done),
        ("cancel_url", &back),
    ];
    let trial = match FirstPayment::of(&shop, Utc::now()) {
        FirstPayment::Now => None,
        FirstPayment::At(at) => Some(("subscription_data[trial_end]", at.timestamp())),
        FirstPayment::AfterDays(days) => Some(("subscription_data[trial_period_days]", days)),
    }
    .map(|(name, value)| (name, value.to_string()));
    form.extend(trial.as_ref().map(|(name, value)| (*name, value.as_str())));
    let session = billing.post("/v1/checkout/sessions", &form).await?;
    let session_id = Stripe::str_field(&session, "id")?;
    let url = Stripe::str_field(&session, "url")?;
    sqlx::query!(
        "UPDATE platform.subscriptions SET checkout_session_id = $2 WHERE tenant_id = $1",
        tenant_id,
        session_id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(url)
}

pub async fn portal(
    db: &PgPool,
    billing: Option<&Billing>,
    tenant_id: Uuid,
    admin_origin: &str,
) -> Result<String, Error> {
    let billing = billing.ok_or_else(not_configured)?;
    let account = sqlx::query!(
        "SELECT stripe_customer_id, currency FROM platform.subscriptions WHERE tenant_id = $1",
        tenant_id
    )
    .fetch_optional(db)
    .await?
    .ok_or_else(|| Error::Conflict {
        code: "no_billing_account",
        detail: "choose a plan first".into(),
    })?;
    let currency = account
        .currency
        .as_deref()
        .and_then(BillingCurrency::parse)
        .unwrap_or(BillingCurrency::Eur);
    let configuration = billing
        .portal_configuration(currency)
        .await?
        .ok_or_else(not_synced)?;
    let back = format!("{}&portal=done", billing_page(admin_origin, tenant_id));
    let form = [
        ("customer", account.stripe_customer_id.as_str()),
        ("configuration", &configuration),
        ("return_url", &back),
    ];
    let session = billing.post("/v1/billing_portal/sessions", &form).await?;
    Stripe::str_field(&session, "url")
}

async fn customer(
    db: &PgPool,
    billing: &Billing,
    tenant_id: Uuid,
    email: &str,
) -> Result<String, Error> {
    let existing = sqlx::query_scalar!(
        "SELECT stripe_customer_id FROM platform.subscriptions WHERE tenant_id = $1",
        tenant_id
    )
    .fetch_optional(db)
    .await?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let name = sqlx::query_scalar!("SELECT name FROM platform.tenants WHERE id = $1", tenant_id)
        .fetch_one(db)
        .await?;
    let form = [
        ("email", email.to_owned()),
        ("name", name),
        ("metadata[tenant_id]", tenant_id.to_string()),
    ]
    .map(|(k, v)| (k.to_owned(), v));
    let created = billing
        .stripe
        .call(
            Method::POST,
            "/v1/customers",
            None,
            Some(&format!("billing-customer-{tenant_id}")),
            &form,
        )
        .await?;
    let id = Stripe::str_field(&created, "id")?;
    Ok(sqlx::query_scalar!(
        "INSERT INTO platform.subscriptions (tenant_id, stripe_customer_id) VALUES ($1, $2)
         ON CONFLICT (tenant_id) DO UPDATE SET tenant_id = EXCLUDED.tenant_id
         RETURNING stripe_customer_id",
        tenant_id,
        id
    )
    .fetch_one(db)
    .await?)
}

pub async fn receive(
    db: &PgPool,
    billing: &Billing,
    signature: &str,
    raw: &[u8],
) -> Result<bool, Error> {
    stripe::receive_for(db, &billing.stripe, signature, raw, EVENT_JOB).await
}

fn stripe_id(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
}

fn subscription_ref<'a>(kind: &str, object: &'a Value) -> Option<(&'a str, &'a str)> {
    let field = |name| object.get(name).and_then(stripe_id);
    match kind {
        "checkout.session.completed" => Some((field("subscription")?, field("customer")?)),
        _ if kind.starts_with("customer.subscription.") => Some((field("id")?, field("customer")?)),
        _ => None,
    }
}

pub async fn process_event(db: &PgPool, billing: &Billing, id: Uuid) -> Result<Processed, Error> {
    let mut tx = db.begin().await?;
    let ev = sqlx::query!(
        "SELECT type, payload, processed_at, outcome, detail
         FROM platform.provider_events WHERE id = $1 FOR UPDATE",
        id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error::NotFound)?;
    if ev.processed_at.is_some() {
        let d = ev.detail.unwrap_or_default();
        return Ok(match ev.outcome.as_deref() {
            Some("applied") => Processed::Applied(d),
            Some("rejected") => Processed::Rejected(d),
            _ => Processed::Ignored(d),
        });
    }
    let object = ev.payload.pointer("/data/object").unwrap_or(&Value::Null);
    let (tenant_id, outcome) = match subscription_ref(&ev.r#type, object) {
        None => (
            None,
            Processed::Ignored(format!("unhandled type {}", ev.r#type)),
        ),
        Some((subscription_id, customer)) => {
            let tenant_id = sqlx::query_scalar!(
                "SELECT tenant_id FROM platform.subscriptions WHERE stripe_customer_id = $1",
                customer
            )
            .fetch_optional(&mut *tx)
            .await?;
            match tenant_id {
                None => (None, Processed::Ignored("unknown customer".into())),
                Some(tenant_id) => {
                    let named = Some(subscription_id);
                    let outcome = reconcile(&mut tx, billing, tenant_id, named).await?;
                    (Some(tenant_id), outcome)
                }
            }
        }
    };
    finish(&mut tx, id, tenant_id, &outcome).await?;
    tx.commit().await?;
    Ok(outcome)
}

// ---------------------------------------------------------------------------------------
// One way from Stripe to our copy

struct Stored {
    customer: String,
    subscription: Option<String>,
    status: Option<String>,
    plan: Option<PaidPlan>,
    /// A Checkout session whose end we have not seen.
    session: Option<String>,
}

impl Stored {
    async fn lock(tx: &mut PgConnection, tenant_id: Uuid) -> Result<Self, Error> {
        let r = sqlx::query!(
            "SELECT stripe_customer_id, stripe_subscription_id, status, plan, checkout_session_id
             FROM platform.subscriptions WHERE tenant_id = $1 FOR UPDATE",
            tenant_id
        )
        .fetch_optional(tx)
        .await?
        .ok_or(Error::NotFound)?;
        Ok(Self {
            customer: r.stripe_customer_id,
            subscription: r.stripe_subscription_id,
            status: r.status,
            plan: r.plan.as_deref().and_then(PaidPlan::parse),
            session: r.checkout_session_id,
        })
    }

    fn is_open(&self) -> bool {
        self.status.as_deref().is_some_and(|s| OPEN.contains(&s))
    }

    fn is_final(&self) -> bool {
        self.status.as_deref().is_none_or(|s| FINAL.contains(&s))
    }
}

/// Reads the waiting Checkout session and the subscription (the one an event `named`, else the
/// stored one) and writes what Stripe says now. Runs under the row lock, so the last one to read
/// is the last one to write.
async fn reconcile(
    tx: &mut PgConnection,
    billing: &Billing,
    tenant_id: Uuid,
    named: Option<&str>,
) -> Result<Processed, Error> {
    let mut stored = Stored::lock(tx, tenant_id).await?;
    let mut read = None;
    if let Some(id) = &stored.session {
        let session = billing.get(&format!("/v1/checkout/sessions/{id}")).await?;
        let status = text(&session, "/status");
        if status == Some("complete")
            && let Some(paid) = session.get("subscription").and_then(stripe_id)
        {
            let outcome = apply(tx, billing, tenant_id, &stored, paid, true).await?;
            read = Some((paid.to_owned(), outcome));
        }
        if matches!(status, Some("complete" | "expired"))
            && !matches!(read, Some((_, Processed::Rejected(_))))
        {
            sqlx::query!(
                "UPDATE platform.subscriptions SET checkout_session_id = NULL WHERE tenant_id = $1",
                tenant_id
            )
            .execute(&mut *tx)
            .await?;
        }
        stored = Stored::lock(tx, tenant_id).await?;
    }
    let next = match named {
        Some(id) => Some(id.to_owned()),
        None if stored.is_final() => None,
        None => stored.subscription.clone(),
    };
    match (next, read) {
        (Some(id), Some((seen, outcome))) if id == seen => Ok(outcome),
        (Some(id), _) => apply(tx, billing, tenant_id, &stored, &id, false).await,
        (None, Some((_, outcome))) => Ok(outcome),
        (None, None) => Ok(Processed::Ignored("nothing to read".into())),
    }
}

/// `ours`: the subscription comes from a Checkout session we opened for this shop.
async fn apply(
    tx: &mut PgConnection,
    billing: &Billing,
    tenant_id: Uuid,
    stored: &Stored,
    id: &str,
    ours: bool,
) -> Result<Processed, Error> {
    let sub = billing.get(&format!("/v1/subscriptions/{id}")).await?;
    if text(&sub, "/customer") != Some(&stored.customer) {
        return Ok(Processed::Rejected("customer mismatch".into()));
    }
    let status = Stripe::str_field(&sub, "status")?;
    let replaced = stored.subscription.as_deref().is_some_and(|s| s != id);
    if replaced && !ours && (stored.is_open() || !OPEN.contains(&status.as_str())) {
        return Ok(Processed::Ignored("an older subscription".into()));
    }
    let price = sub.pointer("/items/data/0/price").unwrap_or(&Value::Null);
    let entitled = ENTITLED.contains(&status.as_str());
    let plan = match text(price, "/metadata/plan").and_then(PaidPlan::parse) {
        Some(plan) => plan,
        // What ended needs no plan any more; what is paid for must name one.
        None if !entitled => stored.plan.unwrap_or(PaidPlan::Launch),
        None => {
            let price = text(price, "/id").unwrap_or("without an id");
            tracing::error!(%tenant_id, price, "the price of a subscription names no plan");
            return Ok(Processed::Rejected(format!("price {price} names no plan")));
        }
    };
    let time = |v: Option<&Value>| {
        v.and_then(Value::as_i64)
            .and_then(|t| DateTime::from_timestamp(t, 0))
    };
    // Newer API versions moved the period end from the subscription to its items.
    let period_end = time(sub.get("current_period_end"))
        .or_else(|| time(sub.pointer("/items/data/0/current_period_end")));
    let currency = text(price, "/currency").and_then(BillingCurrency::parse);
    let interval = text(price, "/recurring/interval").and_then(BillingInterval::parse);
    sqlx::query!(
        "UPDATE platform.subscriptions SET stripe_subscription_id = $2, price_id = $3,
             plan = $4, status = $5, current_period_end = $6, cancel_at_period_end = $7,
             currency = $8, billing_interval = $9, amount_minor = $10, updated_at = now()
         WHERE tenant_id = $1",
        tenant_id,
        id,
        text(price, "/id"),
        plan.as_str(),
        status,
        period_end,
        sub.get("cancel_at_period_end").and_then(Value::as_bool) == Some(true),
        currency.map(BillingCurrency::as_str),
        interval.map(BillingInterval::as_str),
        price.get("unit_amount").and_then(Value::as_i64)
    )
    .execute(&mut *tx)
    .await?;
    if entitled {
        sqlx::query!(
            "UPDATE platform.tenants SET lapsed_at = NULL WHERE id = $1",
            tenant_id
        )
        .execute(&mut *tx)
        .await?;
    } else if matches!(status.as_str(), "canceled" | "unpaid" | "paused") {
        sqlx::query!(
            "UPDATE platform.tenants
             SET lapsed_at = CASE WHEN $3 THEN $2 ELSE coalesce(lapsed_at, $2) END WHERE id = $1",
            tenant_id,
            time(sub.get("ended_at")).unwrap_or_else(Utc::now),
            replaced
        )
        .execute(&mut *tx)
        .await?;
    }
    Ok(Processed::Applied(format!("{status}: {}", plan.as_str())))
}

/// Asks Stripe how this shop stands: after a return from Checkout or the portal.
pub async fn refresh(db: &PgPool, billing: &Billing, tenant_id: Uuid) -> Result<(), Error> {
    let mut tx = db.begin().await?;
    match reconcile(&mut tx, billing, tenant_id, None).await {
        Ok(outcome) => {
            tracing::info!(%tenant_id, ?outcome, "billing refreshed");
            tx.commit().await?;
            Ok(())
        }
        Err(Error::NotFound) => Ok(()),
        Err(e) => Err(e),
    }
}

/// The `billing.sweep` job: every waiting Checkout and every subscription that is not over. It
/// finds what a lost webhook did not say.
pub async fn sweep(db: &PgPool, billing: &Billing) -> Result<(), Error> {
    let open = sqlx::query_scalar!(
        "SELECT tenant_id FROM platform.subscriptions
         WHERE checkout_session_id IS NOT NULL
            OR (stripe_subscription_id IS NOT NULL AND NOT status = ANY($1))
         ORDER BY tenant_id",
        FINAL as &[&str]
    )
    .fetch_all(db)
    .await?;
    for tenant_id in open {
        if let Err(error) = refresh(db, billing, tenant_id).await {
            tracing::error!(%tenant_id, %error, "billing sweep failed for a shop");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Our catalog at Stripe

impl Billing {
    async fn portal_configuration(
        &self,
        currency: BillingCurrency,
    ) -> Result<Option<String>, Error> {
        let all = self
            .get("/v1/billing_portal/configurations?active=true&limit=100")
            .await?;
        let mark = format!("/metadata/{PORTAL_MARK}");
        Ok(listed(&all)
            .iter()
            .find(|c| text(c, &mark) == Some(currency.as_str()))
            .and_then(|c| text(c, "/id"))
            .map(str::to_owned))
    }

    async fn sync_product(&self, plan: &Plan) -> Result<String, Error> {
        let id = format!("commerce_{}", plan.plan.as_str());
        let name = format!("{:?}", plan.plan);
        let path = format!("/v1/products/{id}");
        match self.get(&path).await {
            Ok(p) if text(&p, "/name") == Some(&name) && p["active"] == true => {}
            Ok(_) => {
                self.post(&path, &[("name", &name), ("active", "true")])
                    .await?;
            }
            Err(Error::Conflict { .. }) => {
                self.post("/v1/products", &[("id", &id), ("name", &name)])
                    .await?;
            }
            Err(e) => return Err(e),
        }
        Ok(id)
    }

    async fn sync_price(
        &self,
        plan: &Plan,
        product: &str,
        interval: BillingInterval,
        currency: BillingCurrency,
        changed: &mut Vec<String>,
    ) -> Result<String, Error> {
        let key = lookup_key(plan.plan, interval, currency);
        let amount = plan.price(currency, interval);
        let found = self
            .get(&format!("/v1/prices?active=true&lookup_keys[]={key}"))
            .await?;
        let old = listed(&found).first();
        let same = |p: &&Value| {
            p["unit_amount"] == amount
                && text(p, "/currency").and_then(BillingCurrency::parse) == Some(currency)
                && text(p, "/recurring/interval") == Some(interval.as_str())
                && text(p, "/product") == Some(product)
                && text(p, "/tax_behavior") == Some("exclusive")
                && text(p, "/metadata/plan") == Some(plan.plan.as_str())
        };
        if let Some(price) = old.filter(same) {
            return Stripe::str_field(price, "id");
        }
        let currency = currency.as_str().to_ascii_lowercase();
        let new = self
            .post(
                "/v1/prices",
                &[
                    ("product", product),
                    ("unit_amount", &amount.to_string()),
                    ("currency", &currency),
                    ("recurring[interval]", interval.as_str()),
                    ("tax_behavior", "exclusive"),
                    ("metadata[plan]", plan.plan.as_str()),
                    ("lookup_key", &key),
                    ("transfer_lookup_key", "true"),
                ],
            )
            .await?;
        changed.push(key);
        if let Some(old) = old.and_then(|p| text(p, "/id")) {
            self.post(&format!("/v1/prices/{old}"), &[("active", "false")])
                .await?;
        }
        Stripe::str_field(&new, "id")
    }

    /// Creates or updates the products, the prices and the portal at Stripe from the catalog, for
    /// `api admin sync-plans`. Running it again changes nothing. A changed price becomes a new one;
    /// who pays the old one keeps it. Returns what it made.
    pub async fn sync_plans(&self) -> Result<Vec<String>, Error> {
        let mut changed = Vec::new();
        let mut offers = Vec::new();
        for plan in &PLANS {
            let product = self.sync_product(plan).await?;
            for currency in BillingCurrency::ALL {
                let mut prices = Vec::new();
                for interval in BillingInterval::ALL {
                    let price = self
                        .sync_price(plan, &product, interval, currency, &mut changed)
                        .await?;
                    prices.push(price);
                }
                offers.push((currency, product.clone(), prices));
            }
        }
        for currency in BillingCurrency::ALL {
            let mark = format!("metadata[{PORTAL_MARK}]");
            let update = "features[subscription_update]";
            let mut form: Vec<(String, String)> = [
                (mark.as_str(), currency.as_str()),
                ("features[customer_update][enabled]", "true"),
                ("features[invoice_history][enabled]", "true"),
                ("features[payment_method_update][enabled]", "true"),
                ("features[subscription_cancel][enabled]", "true"),
                ("features[subscription_cancel][mode]", "at_period_end"),
                (&format!("{update}[enabled]"), "true"),
                (&format!("{update}[default_allowed_updates][]"), "price"),
                (&format!("{update}[proration_behavior]"), "always_invoice"),
                (
                    &format!("{update}[trial_update_behavior]"),
                    "continue_trial",
                ),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into();
            for what in ["name", "email", "address", "tax_id"] {
                let name = "features[customer_update][allowed_updates][]";
                form.push((name.to_owned(), what.to_owned()));
            }
            let of_currency = offers.iter().filter(|(c, ..)| *c == currency);
            for (i, (_, product, prices)) in of_currency.enumerate() {
                form.push((format!("{update}[products][{i}][product]"), product.clone()));
                for price in prices {
                    let name = format!("{update}[products][{i}][prices][]");
                    form.push((name, price.clone()));
                }
            }
            let path = "/v1/billing_portal/configurations";
            let path = match self.portal_configuration(currency).await? {
                Some(id) => format!("{path}/{id}"),
                None => {
                    changed.push(format!("portal {}", currency.as_str()));
                    path.to_owned()
                }
            };
            self.stripe
                .call(Method::POST, &path, None, None, &form)
                .await?;
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paying_early_keeps_every_day_of_the_trial() {
        let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let at = |left: Duration| {
            let ends_at = Some(now + left);
            FirstPayment::of(&ShopState::Trial { ends_at }, now)
        };
        for hours in [49, 720] {
            let left = Duration::hours(hours);
            assert_eq!(at(left), FirstPayment::At(now + left));
        }
        for hours in [25, 47, 48] {
            assert_eq!(at(Duration::hours(hours)), FirstPayment::AfterDays(2));
        }
        for hours in [1, 24] {
            assert_eq!(at(Duration::hours(hours)), FirstPayment::AfterDays(1));
        }
        for shop in [
            ShopState::Grace { closes_at: now },
            ShopState::Closed { closed_at: now },
            ShopState::Trial { ends_at: None },
        ] {
            assert_eq!(FirstPayment::of(&shop, now), FirstPayment::Now);
        }
    }

    #[test]
    fn every_price_has_a_key_of_its_own() {
        let mut keys = std::collections::BTreeSet::new();
        for plan in &PLANS {
            for interval in BillingInterval::ALL {
                for currency in BillingCurrency::ALL {
                    keys.insert(lookup_key(plan.plan, interval, currency));
                }
            }
        }
        assert_eq!(keys.len(), 12);
        assert!(keys.contains("grow_year_czk"), "{keys:?}");
    }
}
