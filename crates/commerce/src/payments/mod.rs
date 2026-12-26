//! Payments (spec §7.4, §10.4, A10, A16): per-market method configuration, the gateway
//! interface, payment attempts and the fake gateway's signed events.
//!
//! A10 flow: order placement commits the order with a `pending` attempt; right after the
//! commit the API initializes the attempt at the provider ([`init`], idempotent, the attempt
//! id is the provider's idempotency key) and hands the client its next action. A failed
//! attempt leaves the order `pending` with payment `failed`; the customer retries with a new
//! attempt on the same order ([`retry`]) until the order's payment window closes
//! ([`expire_due`]). Outcomes go through [`apply_outcome`] and the WP9 payment
//! machine, so a success after expiry is recorded as a late payment (order exception, no
//! restock).
//!
//! Adapters: the fake gateway (local/e2e, `PAYMENTS_FAKE=1`), Stripe Connect ([`stripe`]),
//! bank transfer with QR codes and statement matching ([`bank`]) and cash on delivery
//! ([`cod`], collected by the courier, A16).

pub mod bank;
pub mod besteron;
pub mod cod;
pub(crate) mod deadline;
pub mod events;
pub mod exceptions;
pub mod gopay;
mod lzma;
pub mod paypal;
pub mod payu;
pub mod provider;
pub mod qr;
pub(crate) mod start;
pub mod statements;
pub mod stripe;
pub mod tatrapay;

pub use deadline::expire_due;

use std::future::Future;
use std::net::IpAddr;
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, KeyInit, Mac};
use platform::Error;
use platform::crypto::SecretBox;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit;
use crate::catalog::{I18n, check_i18n};
use crate::markets::invalid;
use crate::order_edits;
use crate::orders::{self, status::CodStatus, status::PaymentCommand};
use crate::pricing::cart::Tender;
use events::Message;
use provider::{Cancel, Connection, Payout, ProviderKind, Repay, Sent, Start};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MethodKind {
    Stripe,
    Payu,
    Tatrapay,
    Paypal,
    Besteron,
    Gopay,
    BankTransfer,
    /// Cash on delivery: the fee comes from the shipping method, the order is confirmed on
    /// placement (A16).
    Cod,
    /// Local/test gateway (`PAYMENTS_FAKE=1` only).
    Fake,
}

impl MethodKind {
    pub const ALL: [Self; 9] = [
        Self::Fake,
        Self::Stripe,
        Self::Payu,
        Self::Tatrapay,
        Self::Paypal,
        Self::Besteron,
        Self::Gopay,
        Self::BankTransfer,
        Self::Cod,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stripe => "stripe",
            Self::Payu => "payu",
            Self::Tatrapay => "tatrapay",
            Self::Paypal => "paypal",
            Self::Besteron => "besteron",
            Self::Gopay => "gopay",
            Self::BankTransfer => "bank_transfer",
            Self::Cod => "cod",
            Self::Fake => "fake",
        }
    }

    pub fn parse(s: &str) -> Result<Self, Error> {
        Self::ALL
            .into_iter()
            .find(|m| m.as_str() == s)
            .ok_or_else(|| Error::Internal(format!("unknown payment method {s}")))
    }

    /// The payment window when the merchant did not set one (§10.3: Stripe 1 h, bank transfer
    /// 7 days); cash on delivery has none.
    pub fn default_timeout_minutes(self) -> Option<i32> {
        match self {
            Self::Stripe
            | Self::Payu
            | Self::Tatrapay
            | Self::Paypal
            | Self::Besteron
            | Self::Gopay
            | Self::Fake => Some(60),
            Self::BankTransfer => Some(7 * 24 * 60),
            Self::Cod => None,
        }
    }

    pub fn is_online(self) -> bool {
        match self {
            Self::Stripe
            | Self::Payu
            | Self::Tatrapay
            | Self::Paypal
            | Self::Besteron
            | Self::Gopay
            | Self::Fake => true,
            Self::BankTransfer | Self::Cod => false,
        }
    }

    pub fn returned_by_hand(self) -> bool {
        match self {
            Self::BankTransfer | Self::Cod | Self::Fake | Self::Tatrapay | Self::Besteron => true,
            Self::Stripe | Self::Payu | Self::Paypal | Self::Gopay => false,
        }
    }

    pub fn needs_iban(self) -> bool {
        self.returned_by_hand() && self != Self::Fake
    }

    fn is_set_up_in_modules(self) -> bool {
        matches!(
            self,
            Self::Payu | Self::Tatrapay | Self::Paypal | Self::Besteron | Self::Gopay
        )
    }

    pub fn is_cod(self) -> bool {
        self == Self::Cod
    }
}

pub fn name_key(method: MethodKind, paid_with: Option<&str>) -> String {
    const NAMED: [&str; 5] = ["apple_pay", "blik", "card", "google_pay", "p24"];
    let used = paid_with.filter(|word| method.is_online() && NAMED.contains(word));
    format!("payment.{}", used.unwrap_or(method.as_str()))
}

// ---------------------------------------------------------------------------------------
// Gateways

/// Platform payment settings.
#[derive(Clone, Default)]
pub struct Payments {
    /// `PAYMENTS_FAKE=1`: the fake gateway and its signing secret.
    pub fake: Option<FakeGateway>,
    /// Stripe Connect (real, or stripe-mock + simulator locally).
    pub stripe: Option<stripe::Stripe>,
    pub payu: Option<payu::PayU>,
    pub tatrapay: Option<tatrapay::TatraPay>,
    pub paypal: Option<paypal::PayPal>,
    pub besteron: Option<besteron::Besteron>,
    pub gopay: Option<gopay::GoPay>,
    /// `SECRETS_KEY`: encrypts stored provider credentials (Fio API tokens).
    pub secrets: Option<Arc<SecretBox>>,
}

impl std::fmt::Debug for Payments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Payments")
            .field("fake", &self.fake)
            .field("stripe", &self.stripe)
            .field("payu", &self.payu)
            .field("tatrapay", &self.tatrapay)
            .field("paypal", &self.paypal)
            .field("besteron", &self.besteron)
            .field("gopay", &self.gopay)
            .field("secrets", &self.secrets.is_some())
            .finish()
    }
}

impl Payments {
    /// Whether the platform has an adapter for `kind`. Per tenant and market there is more:
    /// see [`methods`] (a receiving account for bank transfer, a ready Stripe account).
    pub fn available(&self, kind: MethodKind) -> bool {
        match kind {
            MethodKind::Fake => self.fake.is_some(),
            MethodKind::Cod | MethodKind::BankTransfer => true,
            MethodKind::Stripe => self.stripe.is_some(),
            MethodKind::Payu => self.payu.as_ref().is_some_and(payu::PayU::takes_payments),
            MethodKind::Tatrapay => {
                let bank = self.tatrapay.as_ref();
                bank.is_some_and(tatrapay::TatraPay::takes_payments)
            }
            MethodKind::Paypal => {
                let paypal = self.paypal.as_ref();
                paypal.is_some_and(paypal::PayPal::takes_payments)
            }
            MethodKind::Besteron => {
                let besteron = self.besteron.as_ref();
                besteron.is_some_and(besteron::Besteron::takes_payments)
            }
            MethodKind::Gopay => {
                let gopay = self.gopay.as_ref();
                gopay.is_some_and(gopay::GoPay::takes_payments)
            }
        }
    }

    pub fn is_test(&self, kind: MethodKind) -> bool {
        match kind {
            MethodKind::Fake => true,
            MethodKind::Cod | MethodKind::BankTransfer => false,
            MethodKind::Stripe => self.stripe.as_ref().is_some_and(|s| !s.livemode()),
            MethodKind::Payu => self.payu.as_ref().is_some_and(|p| !p.livemode()),
            MethodKind::Tatrapay => self.tatrapay.as_ref().is_some_and(|b| !b.livemode()),
            MethodKind::Paypal => self.paypal.as_ref().is_some_and(|p| !p.livemode()),
            MethodKind::Besteron => self.besteron.as_ref().is_some_and(|b| !b.livemode()),
            MethodKind::Gopay => self.gopay.as_ref().is_some_and(|g| !g.livemode()),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Payer<'a> {
    pub checkout_origin: &'a str,
    pub order_page: &'a str,
    pub ip: Option<IpAddr>,
}

/// What an attempt needs from the provider.
#[derive(Debug, Clone)]
pub struct AttemptInit {
    pub attempt_id: Uuid,
    pub amount_minor: i64,
    pub currency: String,
    /// Relative path on the checkout origin to come back to (the order page).
    pub return_path: String,
}

/// What the customer does next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NextAction {
    /// Go to the provider's page (relative or absolute URL).
    Redirect { url: String },
    /// Nothing to pay online now: cash on delivery, or a bank transfer (the order page shows
    /// the instructions and the QR code).
    None,
    /// Stripe's Payment Element on the order page (loaded only for this action): the intent
    /// lives on the shop's connected account.
    Stripe {
        publishable_key: String,
        account_id: String,
        client_secret: String,
    },
    /// Local mode: no real Stripe key. The order page offers the "Stripe test simulator",
    /// whose buttons make the API emit signed webhook events.
    StripeSimulator,
}

/// A provider-side payment for an attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub provider_ref: String,
    pub action: NextAction,
}

/// A payment provider adapter. `init` must be idempotent per `attempt_id` (it is the
/// provider's idempotency key, A10). WP11 adds Stripe and bank transfer.
pub trait Gateway {
    fn init(&self, attempt: &AttemptInit) -> impl Future<Output = Result<Intent, Error>> + Send;
}

/// The fake gateway: its "provider page" is `/_p/fake-pay/<attempt>` on the checkout origin,
/// whose Succeed/Fail buttons produce events signed with `secret` (verified like a real
/// provider webhook before anything changes).
#[derive(Clone)]
pub struct FakeGateway {
    secret: Vec<u8>,
}

impl std::fmt::Debug for FakeGateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FakeGateway { .. }")
    }
}

impl FakeGateway {
    pub fn new(secret: impl Into<Vec<u8>>) -> Self {
        Self {
            secret: secret.into(),
        }
    }
}

impl Gateway for FakeGateway {
    async fn init(&self, a: &AttemptInit) -> Result<Intent, Error> {
        let mut url = format!("/_p/fake-pay/{}", a.attempt_id);
        if a.return_path.starts_with("/o/") {
            url.push_str("?return=");
            url.push_str(&a.return_path);
        }
        Ok(Intent {
            provider_ref: format!("fake_{}", a.attempt_id.simple()),
            action: NextAction::Redirect { url },
        })
    }
}

/// Cash on delivery: nothing to set up with a provider.
pub struct CodGateway;

impl Gateway for CodGateway {
    async fn init(&self, a: &AttemptInit) -> Result<Intent, Error> {
        Ok(Intent {
            provider_ref: format!("cod_{}", a.attempt_id.simple()),
            action: NextAction::None,
        })
    }
}

/// Outcome of a payment attempt reported by a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Succeeded,
    Failed,
}

/// A fake provider event (the shape a webhook body has).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FakeEvent {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub attempt_id: Uuid,
    pub outcome: Outcome,
    pub amount_minor: i64,
    pub currency: String,
}

/// Signatures older than this are refused (replayed captures).
const SIGNATURE_TOLERANCE_SECS: i64 = 300;

impl FakeGateway {
    fn mac(&self, ts: i64, body: &[u8]) -> Result<Hmac<Sha256>, Error> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret)
            .map_err(|e| Error::Internal(format!("fake gateway key: {e}")))?;
        mac.update(ts.to_string().as_bytes());
        mac.update(b".");
        mac.update(body);
        Ok(mac)
    }

    /// `t=<unix>,v1=<hex HMAC-SHA256(secret, "<t>.<body>")>` (the §8.5 webhook format).
    pub fn sign(&self, body: &[u8], now: DateTime<Utc>) -> Result<String, Error> {
        let ts = now.timestamp();
        let tag = self.mac(ts, body)?.finalize().into_bytes();
        Ok(format!("t={ts},v1={}", hex::encode(tag)))
    }

    /// Verifies a signature header in constant time and its freshness.
    pub fn verify(&self, header: &str, body: &[u8], now: DateTime<Utc>) -> Result<(), Error> {
        let bad = || Error::Unauthorized {
            code: "invalid_signature",
        };
        let mut ts = None;
        let mut sig = None;
        for part in header.split(',') {
            match part.trim().split_once('=') {
                Some(("t", v)) => ts = v.parse::<i64>().ok(),
                Some(("v1", v)) => sig = hex::decode(v).ok(),
                _ => {}
            }
        }
        let (ts, sig) = ts.zip(sig).ok_or_else(bad)?;
        if (now.timestamp() - ts).abs() > SIGNATURE_TOLERANCE_SECS {
            return Err(bad());
        }
        self.mac(ts, body)?.verify_slice(&sig).map_err(|_| bad())
    }
}

// ---------------------------------------------------------------------------------------
// Method configuration

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PaymentMethod {
    pub market_id: Uuid,
    pub kind: MethodKind,
    pub enabled: bool,
    /// Checkout label per locale; empty = the platform's default name.
    pub name_i18n: I18n,
    /// Payment window for unpaid orders; `null` = the method's default.
    pub timeout_minutes: Option<i32>,
    pub position: i32,
    /// Whether the shop can take payments with it now (adapter present and configured).
    pub available: bool,
    /// Why not: `not_configured` (no platform adapter), `no_bank_account` (bank transfer
    /// needs the market's receiving account), `stripe_onboarding` (the connected account
    /// cannot take card payments yet or lost the capability, A11).
    pub unavailable_reason: Option<String>,
}

impl PaymentMethod {
    pub fn timeout(&self) -> Option<Duration> {
        self.timeout_minutes
            .or_else(|| self.kind.default_timeout_minutes())
            .map(|m| Duration::minutes(i64::from(m)))
    }
}

/// A field left out keeps its stored value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PaymentMethodInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_i18n: Option<I18n>,
    /// 5-43200 minutes; `null` = the method's default (Stripe/fake 60, bank transfer 7 days).
    #[serde(
        default,
        deserialize_with = "crate::sent",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(value_type = Option<i32>)]
    pub timeout_minutes: Option<Option<i32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i32>,
}

impl PaymentMethodInput {
    fn validate(&self, kind: MethodKind) -> Result<(), Error> {
        const CODE: &str = "invalid_payment_method";
        if let Some(names) = &self.name_i18n {
            check_i18n("name_i18n", CODE, names, 100, false)?;
        }
        if let Some(Some(t)) = self.timeout_minutes {
            if kind.is_cod() {
                return Err(invalid(CODE, "cash on delivery has no payment window"));
            }
            if !(5..=43_200).contains(&t) {
                return Err(invalid(CODE, "timeout_minutes must be 5-43200"));
            }
        }
        if self.position.is_some_and(|p| !(0..=10_000).contains(&p)) {
            return Err(invalid(CODE, "position must be 0-10000"));
        }
        Ok(())
    }
}

fn usual_position(kind: MethodKind) -> i32 {
    MethodKind::ALL
        .iter()
        .position(|k| *k == kind)
        .and_then(|i| i32::try_from(i).ok())
        .unwrap_or(0)
}

/// Every method kind of a market (unconfigured ones disabled), ordered by position.
pub async fn methods(
    tx: &mut TenantTx,
    payments: &Payments,
    market_id: Uuid,
) -> Result<Vec<PaymentMethod>, Error> {
    let rows = sqlx::query!(
        "SELECT kind, enabled, name_i18n, timeout_minutes, position FROM payment_methods
         WHERE market_id = $1",
        market_id
    )
    .fetch_all(&mut **tx)
    .await?;
    let has_bank_account = bank::account(tx, market_id).await?.is_some();
    let mut out = Vec::new();
    let known = MethodKind::ALL.into_iter();
    for kind in known.filter(|k| !k.is_set_up_in_modules() || payments.available(*k)) {
        let row = rows.iter().find(|r| r.kind == kind.as_str());
        let unavailable_reason = if !payments.available(kind) {
            Some("not_configured")
        } else {
            match kind {
                MethodKind::BankTransfer => (!has_bank_account).then_some("no_bank_account"),
                MethodKind::Stripe => stripe::not_ready(tx, payments).await?,
                MethodKind::Payu => payu::connection::not_ready(tx, payments, market_id).await?,
                MethodKind::Tatrapay => {
                    tatrapay::connection::not_ready(tx, payments, market_id).await?
                }
                MethodKind::Paypal => {
                    paypal::connection::not_ready(tx, payments, market_id).await?
                }
                MethodKind::Besteron => {
                    besteron::connection::not_ready(tx, payments, market_id).await?
                }
                MethodKind::Gopay => gopay::connection::not_ready(tx, payments, market_id).await?,
                MethodKind::Cod | MethodKind::Fake => None,
            }
        };
        out.push(PaymentMethod {
            market_id,
            kind,
            enabled: row.is_some_and(|r| r.enabled),
            name_i18n: row
                .map(|r| serde_json::from_value(r.name_i18n.clone()))
                .transpose()
                .map_err(|e| Error::Internal(format!("stored payment method: {e}")))?
                .unwrap_or_default(),
            timeout_minutes: row.and_then(|r| r.timeout_minutes),
            position: row.map_or(usual_position(kind), |r| r.position),
            available: unavailable_reason.is_none(),
            unavailable_reason: unavailable_reason.map(str::to_owned),
        });
    }
    out.sort_by_key(|m| m.position);
    Ok(out)
}

/// Configures one method of a market (payment settings: the caller checks role and fresh
/// authentication, A9).
pub async fn configure(
    tx: &mut TenantTx,
    actor: &str,
    payments: &Payments,
    market_id: Uuid,
    kind: MethodKind,
    input: &PaymentMethodInput,
) -> Result<PaymentMethod, Error> {
    input.validate(kind)?;
    if kind.is_set_up_in_modules() && !payments.available(kind) {
        return Err(Error::NotFound);
    }
    sqlx::query_scalar!("SELECT id FROM markets WHERE id = $1", market_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::NotFound)?;
    sqlx::query!(
        "INSERT INTO payment_methods (tenant_id, market_id, kind, enabled, name_i18n, timeout_minutes, position)
         VALUES ($1, $2, $3, coalesce($4::bool, false), coalesce($5::jsonb, '{}'), $6::int,
                 coalesce($7::int, $9::int))
         ON CONFLICT (tenant_id, market_id, kind) DO UPDATE SET
             enabled = coalesce($4, payment_methods.enabled),
             name_i18n = coalesce($5, payment_methods.name_i18n),
             timeout_minutes = CASE WHEN $8 THEN $6 ELSE payment_methods.timeout_minutes END,
             position = coalesce($7, payment_methods.position), updated_at = now()",
        tx.tenant_id(),
        market_id,
        kind.as_str(),
        input.enabled,
        input
            .name_i18n
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|e| Error::Internal(e.to_string()))?,
        input.timeout_minutes.flatten(),
        input.position,
        input.timeout_minutes.is_some(),
        usual_position(kind)
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "payment_method.configured",
        "payment_method",
        Some(&format!("{market_id}:{}", kind.as_str())),
        &json!({ "kind": kind, "input": input }),
    )
    .await?;
    methods(tx, payments, market_id)
        .await?
        .into_iter()
        .find(|m| m.kind == kind)
        .ok_or_else(|| Error::Internal("configured method vanished".into()))
}

// ---------------------------------------------------------------------------------------
// Attempts

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AttemptStatus {
    Pending,
    Succeeded,
    Failed,
    Expired,
}

impl AttemptStatus {
    fn parse(s: &str) -> Self {
        match s {
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "expired" => Self::Expired,
            _ => Self::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Attempt {
    pub id: Uuid,
    pub order_id: Uuid,
    /// The change of a paid order's items this pays the difference of.
    pub edit_id: Option<Uuid>,
    pub method: MethodKind,
    pub status: AttemptStatus,
    pub amount_minor: i64,
    pub currency: String,
    /// Set once the provider knows the attempt (after `init`).
    pub provider_ref: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    /// Bank transfer: the variable symbol (A25).
    pub variable_symbol: Option<String>,
    /// Cash on delivery (A16): where the money is.
    pub cod_status: Option<CodStatus>,
    pub tender: Option<Tender>,
    pub collector: Option<cod::Collector>,
    /// What the customer paid with, as the provider calls it.
    pub paid_with: Option<String>,
    /// When the bank first said that the customer had chosen how to pay (TatraPay).
    pub chosen_at: Option<DateTime<Utc>>,
    /// When the bank first said that the money is on its way (TatraPay).
    pub authorized_at: Option<DateTime<Utc>>,
}

/// One attempt. Attempts change only under their order's row lock (`orders::lock`), so
/// reading one after taking that lock sees settled data.
pub async fn attempt(tx: &mut TenantTx, id: Uuid) -> Result<Attempt, Error> {
    let r = sqlx::query!(
        "SELECT id, order_id, edit_id, method, status, amount_minor, currency, provider_ref,
                expires_at, created_at, completed_at, variable_symbol, cod_status, tender, collector,
                paid_with, chosen_at, authorized_at
         FROM payment_attempts WHERE id = $1",
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    Ok(Attempt {
        id: r.id,
        order_id: r.order_id,
        edit_id: r.edit_id,
        method: MethodKind::parse(&r.method)?,
        status: AttemptStatus::parse(&r.status),
        amount_minor: r.amount_minor,
        currency: r.currency,
        provider_ref: r.provider_ref,
        expires_at: r.expires_at,
        created_at: r.created_at,
        completed_at: r.completed_at,
        variable_symbol: r.variable_symbol,
        cod_status: r
            .cod_status
            .as_deref()
            .map(|s| s.parse::<CodStatus>())
            .transpose()
            .map_err(|()| Error::Internal("stored COD status".into()))?,
        tender: r.tender.as_deref().map(cod::parse_tender).transpose()?,
        collector: r
            .collector
            .as_deref()
            .map(cod::Collector::parse)
            .transpose()?,
        paid_with: r.paid_with,
        chosen_at: r.chosen_at,
        authorized_at: r.authorized_at,
    })
}

/// The attempts of an order, oldest first.
pub async fn attempts(tx: &mut TenantTx, order_id: Uuid) -> Result<Vec<Attempt>, Error> {
    let ids = sqlx::query_scalar!(
        "SELECT id FROM payment_attempts WHERE order_id = $1 ORDER BY created_at, id",
        order_id
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        out.push(attempt(tx, id).await?);
    }
    Ok(out)
}

/// A new pending attempt for the order's total (placement or a retry). A bank transfer
/// carries its receiving account, variable symbol and instructions (A25); cash on delivery
/// starts `pending` with an unknown tender (A16).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn create_attempt(
    tx: &mut TenantTx,
    order_id: Uuid,
    edit_id: Option<Uuid>,
    method: MethodKind,
    amount_minor: i64,
    currency: &str,
    expires_at: Option<DateTime<Utc>>,
    bank: Option<&bank::Details>,
) -> Result<Uuid, Error> {
    if (method == MethodKind::BankTransfer) != bank.is_some() {
        return Err(Error::Internal(
            "bank details belong to bank transfers".into(),
        ));
    }
    let cod = method.is_cod();
    Ok(sqlx::query_scalar!(
        "INSERT INTO payment_attempts (id, tenant_id, order_id, method, amount_minor, currency,
             expires_at, bank_account_id, variable_symbol, instructions, cod_status, tender,
             edit_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10,
                 CASE WHEN $11 THEN 'pending' END, CASE WHEN $11 THEN 'unknown' END, $12)
         RETURNING id",
        crate::id::new_id(),
        tx.tenant_id(),
        order_id,
        method.as_str(),
        amount_minor,
        currency,
        expires_at,
        bank.map(|b| b.account_id),
        bank.map(|b| b.variable_symbol.clone()),
        bank.map(|b| b.instructions.clone()),
        cod,
        edit_id
    )
    .fetch_one(&mut **tx)
    .await?)
}

/// Initializes an attempt at its provider (A10), idempotently: the provider reference is
/// stored once, later calls rebuild the same next action. `409 attempt_not_pending` once the
/// attempt is finished.
pub async fn init(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    payments: &Payments,
    attempt_id: Uuid,
    payer: Payer<'_>,
) -> Result<NextAction, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let a = attempt(&mut tx, attempt_id).await?;
    let window = sqlx::query!(
        "SELECT status, payment_expires_at, number, locale, email FROM orders WHERE id = $1",
        a.order_id
    )
    .fetch_one(&mut *tx)
    .await?;
    // The deadline holds whether or not the expiry job ran yet (A10).
    let payable = match a.edit_id {
        Some(edit) => order_edits::waiting(&mut tx, a.order_id)
            .await?
            .is_some_and(|w| w.id == edit && w.open()),
        None => {
            matches!(window.status.as_str(), "pending" | "confirmed")
                && window.payment_expires_at.is_none_or(|e| e > Utc::now())
        }
    };
    let connection = match a.method.provider() {
        Some(provider) => provider.connect(&mut tx, payments).await?,
        None => None,
    };
    let fee_bps = sqlx::query_scalar!(
        "SELECT application_fee_bps FROM platform.tenants WHERE id = $1",
        tenant_id
    )
    .fetch_one(&mut *tx)
    .await?;
    let shop = sqlx::query_scalar!("SELECT name FROM platform.tenants WHERE id = $1", tenant_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    if a.status != AttemptStatus::Pending {
        return Err(not_pending());
    }
    if !payable {
        return Err(Error::Conflict {
            code: "payment_window_closed",
            detail: "the time to pay this order ran out".into(),
        });
    }
    let req = AttemptInit {
        attempt_id,
        amount_minor: a.amount_minor,
        currency: a.currency.clone(),
        return_path: payer.order_page.to_owned(),
    };
    let intent = match a.method {
        MethodKind::Fake => {
            payments
                .fake
                .as_ref()
                .ok_or_else(unavailable)?
                .init(&req)
                .await?
        }
        MethodKind::Cod => CodGateway.init(&req).await?,
        // The instructions were fixed at placement; the order page shows them.
        MethodKind::BankTransfer => Intent {
            provider_ref: format!("vs_{}", a.variable_symbol.clone().unwrap_or_default()),
            action: NextAction::None,
        },
        MethodKind::Stripe
        | MethodKind::Payu
        | MethodKind::Tatrapay
        | MethodKind::Paypal
        | MethodKind::Besteron
        | MethodKind::Gopay => {
            let start = Start {
                tenant_id,
                order_id: a.order_id,
                attempt_id,
                amount_minor: a.amount_minor,
                currency: a.currency,
                description: format!("{shop} {}", window.number),
                platform_fee_bps: fee_bps,
                order_number: window.number.to_string(),
                email: window.email,
                locale: window.locale,
                checkout_origin: payer.checkout_origin.to_owned(),
                return_url: format!("{}{}", payer.checkout_origin, payer.order_page),
                customer_ip: payer.ip,
                expires_at: a.expires_at,
            };
            match connection.ok_or_else(unavailable)? {
                Connection::Stripe(c) => c.start(&start, a.provider_ref.as_deref()).await?,
                Connection::Payu(c) => return c.start(db, &start).await,
                Connection::Tatrapay(c) => return c.start(db, &start).await,
                Connection::Paypal(c) => return c.start(db, &start).await,
                Connection::Besteron(c) => return c.start(db, &start).await,
                Connection::Gopay(c) => return c.start(db, &start).await,
            }
        }
    };
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    orders::lock(&mut tx, a.order_id).await?;
    if attempt(&mut tx, attempt_id).await?.status != AttemptStatus::Pending {
        return Err(not_pending());
    }
    sqlx::query!(
        "UPDATE payment_attempts SET provider_ref = $2, updated_at = now()
         WHERE id = $1 AND provider_ref IS NULL",
        attempt_id,
        intent.provider_ref
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(intent.action)
}

fn not_pending() -> Error {
    Error::Conflict {
        code: "attempt_not_pending",
        detail: "this payment attempt is already finished".into(),
    }
}

pub(crate) fn in_progress() -> Error {
    Error::Conflict {
        code: "payment_in_progress",
        detail: "the customer is paying right now; try again in a moment".into(),
    }
}

fn unavailable() -> Error {
    Error::Unavailable("this payment method is not available".into())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenPayment {
    attempt: Uuid,
    provider: ProviderKind,
    reference: String,
    currency: String,
}

pub(crate) async fn open_payments(
    tx: &mut TenantTx,
    order_id: Uuid,
    edit_id: Option<Uuid>,
) -> Result<Vec<OpenPayment>, Error> {
    let rows = sqlx::query!(
        r#"SELECT id, method, provider_ref AS "reference!", currency FROM payment_attempts
           WHERE order_id = $1 AND edit_id IS NOT DISTINCT FROM $2
             AND status IN ('pending', 'failed') AND provider_ref IS NOT NULL
             AND final_at IS NULL ORDER BY id"#,
        order_id,
        edit_id
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut open = Vec::new();
    for r in rows {
        if let Some(provider) = MethodKind::parse(&r.method)?.provider() {
            open.push(OpenPayment {
                attempt: r.id,
                provider,
                reference: r.reference,
                currency: r.currency,
            });
        }
    }
    Ok(open)
}

async fn ask_to_cancel(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant_id: Uuid,
    payment: &OpenPayment,
) -> Result<Cancel, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let connection = payment.provider.connect(&mut tx, payments).await?;
    tx.commit().await?;
    let connection = connection.ok_or_else(unavailable)?;
    let answer = connection
        .cancel(db, tenant_id, &payment.reference, &payment.currency)
        .await?;
    if payment.provider != ProviderKind::Stripe && matches!(answer, Cancel::Cancelled) {
        let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
        is_final(&mut tx, payment.provider, &payment.reference).await?;
        tx.commit().await?;
    }
    Ok(answer)
}

async fn is_final(tx: &mut TenantTx, provider: ProviderKind, payment: &str) -> Result<(), Error> {
    let order_id = sqlx::query_scalar!(
        "UPDATE payment_attempts SET final_at = now(), ask_at = NULL
         WHERE method = $1 AND provider_ref = $2 AND final_at IS NULL RETURNING order_id",
        provider.as_str(),
        payment
    )
    .fetch_optional(&mut **tx)
    .await?;
    match order_id {
        Some(order_id) => free_without_money_on_its_way(tx, provider, order_id).await,
        None => Ok(()),
    }
}

async fn free_without_money_on_its_way(
    tx: &mut TenantTx,
    provider: ProviderKind,
    order_id: Uuid,
) -> Result<(), Error> {
    let mut order = orders::lock(tx, order_id).await?;
    if order.payment_status == "authorized"
        && money_on_its_way(tx, order_id, None, None).await?.is_none()
    {
        let actor = provider.as_str();
        orders::apply_payment(tx, &mut order, PaymentCommand::Fail, actor).await?;
        let another_is_open = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM payment_attempts WHERE order_id = $1
                   AND edit_id IS NULL AND status = 'pending' AND final_at IS NULL) AS "open!""#,
            order_id
        )
        .fetch_one(&mut **tx)
        .await?;
        if another_is_open {
            orders::apply_payment(tx, &mut order, PaymentCommand::Retry, actor).await?;
        }
    }
    Ok(())
}

pub(crate) async fn money_on_its_way(
    tx: &mut TenantTx,
    order_id: Uuid,
    edit_id: Option<Uuid>,
    besides: Option<Uuid>,
) -> Result<Option<DateTime<Utc>>, Error> {
    Ok(sqlx::query_scalar!(
        "SELECT max(authorized_at) FROM payment_attempts
         WHERE order_id = $1 AND edit_id IS NOT DISTINCT FROM $2 AND final_at IS NULL
           AND id IS DISTINCT FROM $3",
        order_id,
        edit_id,
        besides
    )
    .fetch_one(&mut **tx)
    .await?)
}

pub(crate) fn at_bank() -> Error {
    Error::Conflict {
        code: "payment_at_bank",
        detail: "the bank already has this payment".into(),
    }
}

/// Takes the money of those who agreed in time. Only PayPal waits for us to do it.
pub(crate) async fn take_agreed(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant_id: Uuid,
    open: &[OpenPayment],
) -> Result<(), Error> {
    for payment in open.iter().filter(|p| p.provider == ProviderKind::Paypal) {
        let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
        let paypal = paypal::connection::Connection::open(&mut tx, payments).await?;
        tx.commit().await?;
        let paypal = paypal.ok_or_else(unavailable)?;
        paypal::settle::settle(db, &paypal, tenant_id, payment.attempt).await?;
    }
    Ok(())
}

pub(crate) async fn cancel_payments(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant_id: Uuid,
    open: &[OpenPayment],
) -> Result<(), Error> {
    for payment in open {
        match ask_to_cancel(db, payments, tenant_id, payment).await? {
            Cancel::Cancelled | Cancel::RanOut => {}
            Cancel::TooLate => return Err(in_progress()),
            Cancel::AlreadyPaid { success } => {
                record_paid(db, tenant_id, payment, &success).await?;
                return Err(in_progress());
            }
        }
    }
    Ok(())
}

pub(crate) async fn cancel_or_collect_paid(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant_id: Uuid,
    order_id: Uuid,
) -> Result<Vec<(OpenPayment, Message)>, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let open = match orders::lock(&mut tx, order_id).await?.status.as_str() {
        "pending" => open_payments(&mut tx, order_id, None).await?,
        _ => Vec::new(),
    };
    tx.commit().await?;
    let mut paid = Vec::new();
    for payment in open {
        match ask_to_cancel(db, payments, tenant_id, &payment).await {
            Ok(Cancel::AlreadyPaid { success }) => paid.push((payment, success)),
            Ok(Cancel::Cancelled | Cancel::RanOut | Cancel::TooLate) => {}
            Err(e) => tracing::warn!(order = %order_id, error = %e, "payment not cancelled"),
        }
    }
    Ok(paid)
}

pub(crate) async fn record_paid(
    db: &sqlx::PgPool,
    tenant_id: Uuid,
    payment: &OpenPayment,
    message: &Message,
) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let outcome = payment.provider.apply(&mut tx, message).await?;
    tx.commit().await?;
    tracing::info!(payment = %payment.reference, ?outcome, "paid when asked to cancel");
    Ok(())
}

/// A new attempt after a failed one (A10), within the order's payment window.
pub async fn retry(tx: &mut TenantTx, payments: &Payments, order_id: Uuid) -> Result<Uuid, Error> {
    let mut order = orders::lock(tx, order_id).await?;
    let method = MethodKind::parse(&order.payment_method)?;
    if !payments.available(method) {
        return Err(unavailable());
    }
    let open = sqlx::query_scalar!(
        "SELECT id FROM payment_attempts WHERE order_id = $1 AND status = 'pending'",
        order_id
    )
    .fetch_optional(&mut **tx)
    .await?;
    let change = order_edits::waiting(tx, order_id).await?;
    let window_open = match &change {
        Some(w) => w.open(),
        None => {
            order.status == "pending" && order.payment_expires_at.is_none_or(|e| e > Utc::now())
        }
    };
    if open.is_some() || !window_open || !method.is_online() {
        return Err(Error::Conflict {
            code: "retry_not_allowed",
            detail: "this order cannot be paid again".into(),
        });
    }
    let edit_id = change.as_ref().map(|w| w.id);
    let on_its_way = money_on_its_way(tx, order_id, edit_id, None).await?;
    if on_its_way.is_some() {
        return Err(at_bank());
    }
    if order.payment_status == "failed" {
        orders::apply_payment(tx, &mut order, PaymentCommand::Retry, "customer").await?;
    }
    let id = create_attempt(
        tx,
        order_id,
        edit_id,
        method,
        change
            .as_ref()
            .map_or(order.total_minor, |w| w.difference_minor()),
        &order.currency,
        change
            .as_ref()
            .map_or(order.payment_expires_at, |w| Some(w.expires_at)),
        None,
    )
    .await?;
    orders::event(
        tx,
        order_id,
        "payment_attempt_created",
        &json!({ "attempt_id": id, "method": method }),
        "customer",
    )
    .await?;
    Ok(id)
}

/// Applies a provider outcome to an attempt and its order. Idempotent: a repeated outcome is
/// a no-op; a success on an expired attempt or a cancelled order is recorded as a late
/// payment (A10). Returns the attempt afterwards.
pub async fn apply_outcome(
    tx: &mut TenantTx,
    attempt_id: Uuid,
    outcome: Outcome,
    actor: &str,
) -> Result<Attempt, Error> {
    let order_id = attempt(tx, attempt_id).await?.order_id;
    // Attempts change only under the order's lock (placement, retries, expiry, outcomes).
    let mut order = orders::lock(tx, order_id).await?;
    let overdue = order.payment_expires_at.filter(|e| *e <= Utc::now());
    if order.status == "pending"
        && let Some(e) = overdue
        && deadline::awaited_payments(tx, order_id, None, e)
            .await?
            .is_empty()
    {
        orders::expire_unpaid(tx, &mut order, "system").await?;
    }
    order_edits::lapse(tx, order_id).await?;
    let a = attempt(tx, attempt_id).await?;
    let target = match outcome {
        Outcome::Succeeded => AttemptStatus::Succeeded,
        Outcome::Failed => AttemptStatus::Failed,
    };
    // Repeated outcomes, and a failure for an attempt that already expired, change nothing (the
    // expiry above must still commit).
    if a.status == target || (outcome == Outcome::Failed && a.status == AttemptStatus::Expired) {
        return Ok(a);
    }
    let accepts = match outcome {
        // Money is never refused: a success after expiry is still recorded (A10).
        Outcome::Succeeded => matches!(
            a.status,
            AttemptStatus::Pending | AttemptStatus::Expired | AttemptStatus::Failed
        ),
        Outcome::Failed => a.status == AttemptStatus::Pending,
    };
    if !accepts {
        return Err(Error::Conflict {
            code: "attempt_finished",
            detail: format!("the attempt is already {:?}", a.status).to_lowercase(),
        });
    }
    let status = match target {
        AttemptStatus::Succeeded => "succeeded",
        _ => "failed",
    };
    sqlx::query!(
        "UPDATE payment_attempts SET status = $2, completed_at = now(), updated_at = now()
         WHERE id = $1",
        attempt_id,
        status
    )
    .execute(&mut **tx)
    .await?;
    orders::event(
        tx,
        order.id,
        match outcome {
            Outcome::Succeeded => "payment_succeeded",
            Outcome::Failed => "payment_failed",
        },
        &json!({ "attempt_id": attempt_id, "method": a.method, "amount_minor": a.amount_minor }),
        actor,
    )
    .await?;
    match outcome {
        Outcome::Succeeded if a.edit_id.is_some() => {
            order_edits::difference_paid(tx, &mut order, &a, actor).await?;
        }
        // Another attempt already paid the order: the money is recorded, never refused, and the
        // order is flagged for a refund (A10).
        Outcome::Succeeded
            if matches!(
                order.payment_status.as_str(),
                "paid" | "partially_refunded" | "refunded"
            ) =>
        {
            orders::flag_exception(tx, &order, "duplicate_payment", actor).await?;
        }
        Outcome::Succeeded if a.status == AttemptStatus::Expired && order.status == "pending" => {
            orders::flag_exception(tx, &order, "late_payment", actor).await?;
        }
        Outcome::Succeeded => {
            // The order is paid: attempts still open elsewhere must not take money too.
            sqlx::query!(
                "UPDATE payment_attempts SET status = 'expired', completed_at = now(), updated_at = now()
                 WHERE order_id = $1 AND status = 'pending' AND id <> $2",
                order.id,
                attempt_id
            )
            .execute(&mut **tx)
            .await?;
            orders::payment_succeeded(tx, &mut order, attempt_id, actor).await?;
        }
        // A late failure (after the payment already moved on) changes nothing else.
        Outcome::Failed if matches!(order.payment_status.as_str(), "unpaid" | "authorized") => {
            let others = money_on_its_way(tx, order_id, a.edit_id, Some(attempt_id)).await?;
            if others.is_none() {
                orders::apply_payment(tx, &mut order, PaymentCommand::Fail, actor).await?;
            }
        }
        Outcome::Failed => {}
    }
    attempt(tx, attempt_id).await
}

// ---------------------------------------------------------------------------------------
// Refunds (§7.4, A11; the admin flows arrive with WP12)

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RefundStatus {
    Pending,
    Succeeded,
    Failed,
}

impl RefundStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            _ => Self::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Refund {
    pub id: Uuid,
    pub order_id: Uuid,
    pub attempt_id: Uuid,
    pub amount_minor: i64,
    pub currency: String,
    pub status: RefundStatus,
    pub provider_ref: Option<String>,
    pub reason: Option<String>,
}

pub async fn refund_row(tx: &mut TenantTx, id: Uuid) -> Result<Refund, Error> {
    let r = sqlx::query!(
        "SELECT id, order_id, attempt_id, amount_minor, currency, status, provider_ref, reason
         FROM refunds WHERE id = $1",
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    Ok(Refund {
        id: r.id,
        order_id: r.order_id,
        attempt_id: r.attempt_id,
        amount_minor: r.amount_minor,
        currency: r.currency,
        status: RefundStatus::parse(&r.status),
        provider_ref: r.provider_ref,
        reason: r.reason,
    })
}

/// A successful payment of an order and the money it can still give back: every refund limit
/// comes from here.
pub(crate) struct Refundable {
    pub order_id: Uuid,
    pub attempt_id: Uuid,
    pub retained: bool,
    /// What the customer was to pay.
    pub asked: i64,
    /// What came in: all matched transfers of a bank payment.
    pub received: i64,
    /// Succeeded refunds.
    pub refunded: i64,
    /// Succeeded and pending refunds.
    pub reserved: i64,
}

impl Refundable {
    /// The most that ever goes back. What came in over the asked amount is returned at the bank.
    pub fn limit(&self) -> i64 {
        self.asked.min(self.received)
    }

    pub fn left(&self) -> i64 {
        (self.limit() - self.reserved).max(0)
    }
}

pub(crate) fn short_left(payments: &[Refundable], order_id: Uuid) -> Option<i64> {
    let kept = || {
        payments
            .iter()
            .filter(|p| p.order_id == order_id && p.retained)
    };
    kept()
        .any(|p| p.received < p.asked)
        .then(|| kept().map(Refundable::left).sum())
}

pub(crate) async fn refundable(
    tx: &mut TenantTx,
    orders: &[Uuid],
) -> Result<Vec<Refundable>, Error> {
    if orders.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_as!(
        Refundable,
        r#"SELECT a.order_id, a.id AS attempt_id, a.amount_minor AS asked,
                  (a.id IS NOT DISTINCT FROM o.paid_attempt_id OR EXISTS (
                      SELECT FROM order_edits e WHERE e.paid_attempt_id = a.id)) AS "retained!",
                  coalesce((SELECT sum(t.amount_minor) FROM bank_transactions t
                      WHERE t.attempt_id = a.id AND t.status = 'matched'),
                      a.amount_minor)::bigint AS "received!",
                  coalesce((SELECT sum(r.amount_minor) FROM refunds r
                      WHERE r.attempt_id = a.id AND r.status = 'succeeded'), 0)::bigint
                      AS "refunded!",
                  coalesce((SELECT sum(r.amount_minor) FROM refunds r
                      WHERE r.attempt_id = a.id AND r.status <> 'failed'), 0)::bigint
                      AS "reserved!"
           FROM payment_attempts a JOIN orders o ON o.id = a.order_id
           WHERE a.order_id = ANY($1) AND a.status = 'succeeded'
           ORDER BY a.created_at, a.id"#,
        orders
    )
    .fetch_all(&mut **tx)
    .await?)
}

/// Refunds `amount_minor` of one successful attempt (the order's payment, or a duplicate/late
/// payment to return). The balance is reserved in the same transaction (pending refunds count),
/// so concurrent or repeated calls cannot refund more than was paid.
///
/// Stripe refunds go through the API with the refund id as idempotency key and
/// `refund_application_fee=true` (A11). An ambiguous failure (timeout, 5xx) keeps the refund
/// `pending` and its balance reserved: [`retry_refund`] repeats it with the same key, and
/// Stripe's `refund.*` webhooks reconcile it either way. A rejection marks it `failed`. Bank
/// transfer and cash on delivery are paid back outside the platform and recorded as done.
/// `409 nothing_to_refund` when the amount exceeds what is left.
#[allow(clippy::too_many_arguments)]
pub async fn refund(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant_id: Uuid,
    attempt_id: Uuid,
    amount_minor: i64,
    reason: Option<&str>,
    actor: &str,
) -> Result<Refund, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let order_id = attempt(&mut tx, attempt_id).await?.order_id;
    let mut order = orders::lock(&mut tx, order_id).await?;
    let (id, manual) = record_refund(
        &mut tx,
        &mut order,
        attempt_id,
        amount_minor,
        reason,
        actor,
        &RefundDetails::default(),
    )
    .await?;
    tx.commit().await?;
    if manual {
        let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
        let r = refund_row(&mut tx, id).await?;
        tx.commit().await?;
        return Ok(r);
    }
    submit_refund(db, payments, tenant_id, id).await
}

/// What a refund covered (WP12): the reversed allocations, the credit note, the withdrawal and
/// the account a bank refund goes to.
#[derive(Debug, Clone, Default)]
pub struct RefundDetails {
    pub lines: Option<serde_json::Value>,
    pub withdrawal_id: Option<Uuid>,
    pub iban: Option<String>,
    pub credit_note_id: Option<Uuid>,
    pub edit_id: Option<Uuid>,
    pub part_of: Option<Uuid>,
}

/// Records a refund of `amount_minor` of a successful attempt under the (locked) order: the
/// balance is reserved (pending refunds count), bank/COD refunds are recorded as done and
/// settled.
pub(crate) async fn record_refund(
    tx: &mut TenantTx,
    order: &mut orders::OrderRow,
    attempt_id: Uuid,
    amount_minor: i64,
    reason: Option<&str>,
    actor: &str,
    details: &RefundDetails,
) -> Result<(Uuid, bool), Error> {
    let reason = reason.map(str::trim).filter(|r| !r.is_empty());
    if reason.is_some_and(|r| r.chars().count() > 500) {
        return Err(invalid(
            "invalid_refund",
            "the reason is at most 500 characters",
        ));
    }
    let order_id = order.id;
    let tenant_id = tx.tenant_id();
    let paid = attempt(tx, attempt_id).await?;
    if paid.order_id != order_id {
        return Err(Error::NotFound);
    }
    if paid.status != AttemptStatus::Succeeded {
        return Err(Error::Conflict {
            code: "nothing_to_refund",
            detail: "the payment attempt did not succeed".into(),
        });
    }
    let left = refundable(tx, &[order_id])
        .await?
        .iter()
        .find(|p| p.attempt_id == attempt_id)
        .map_or(0, Refundable::left);
    if amount_minor <= 0 || amount_minor > left {
        return Err(Error::Conflict {
            code: "nothing_to_refund",
            detail: format!("at most {left} can be refunded"),
        });
    }
    let manual = paid.method.returned_by_hand();
    let id = crate::id::new_id();
    let status = if manual {
        RefundStatus::Succeeded
    } else {
        RefundStatus::Pending
    };
    sqlx::query!(
        "INSERT INTO refunds (id, tenant_id, order_id, attempt_id, amount_minor, currency, reason,
             status, created_by, lines, withdrawal_id, iban, credit_note_id, edit_id, part_of)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
        id,
        tenant_id,
        order_id,
        attempt_id,
        amount_minor,
        paid.currency,
        reason,
        status.as_str(),
        actor,
        details.lines,
        details.withdrawal_id,
        details.iban,
        details.credit_note_id,
        details.edit_id,
        details.part_of
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "refund.created",
        "order",
        Some(&order_id.to_string()),
        &json!({ "refund_id": id, "attempt_id": attempt_id, "amount_minor": amount_minor,
                 "method": paid.method, "reason": reason }),
    )
    .await?;
    if manual {
        settle_refunds(tx, order, actor).await?;
    }
    Ok((id, manual))
}

pub async fn retry_refund(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant_id: Uuid,
    refund_id: Uuid,
) -> Result<Refund, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let r = refund_row(&mut tx, refund_id).await?;
    tx.commit().await?;
    if r.status != RefundStatus::Pending {
        return Ok(r);
    }
    submit_refund(db, payments, tenant_id, refund_id).await
}

pub(crate) async fn check_refund(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant_id: Uuid,
    refund_id: Uuid,
) -> Result<Refund, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let r = refund_row(&mut tx, refund_id).await?;
    tx.commit().await?;
    if r.status != RefundStatus::Pending {
        return Ok(r);
    }
    settle_with_provider(db, payments, tenant_id, refund_id, false).await
}

pub(crate) async fn submit_refund(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant_id: Uuid,
    refund_id: Uuid,
) -> Result<Refund, Error> {
    settle_with_provider(db, payments, tenant_id, refund_id, true).await
}

async fn part_may_go(db: &sqlx::PgPool, tenant_id: Uuid, refund_id: Uuid) -> Result<bool, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let part = sqlx::query!(
        r#"SELECT r.status = 'pending' AS "pending!", first.finalized_at IS NOT NULL AS "accepted!"
           FROM refunds r JOIN refunds first ON first.id = r.part_of WHERE r.id = $1"#,
        refund_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    match part {
        Some(p) if p.pending && !p.accepted => Err(Error::Unavailable(
            "the other payment of the order is refunded first; this one follows".into(),
        )),
        Some(p) => Ok(p.pending),
        None => Ok(true),
    }
}

async fn settle_with_provider(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant_id: Uuid,
    refund_id: Uuid,
    send_unknown: bool,
) -> Result<Refund, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let r = refund_row(&mut tx, refund_id).await?;
    let paid = attempt(&mut tx, r.attempt_id).await?;
    let internal = |detail: &str| Error::Internal(detail.into());
    let provider = paid.method.provider();
    let provider = provider.ok_or_else(|| internal("pending refund without a provider"))?;
    let connection = provider.connect(&mut tx, payments).await?;
    let connection = connection.ok_or_else(unavailable)?;
    let payment = paid.provider_ref;
    let payment = payment.ok_or_else(|| internal("payment without the provider's reference"))?;
    let sold = sqlx::query!(
        "SELECT o.number, a.capture_id, r.created_at FROM refunds r
         JOIN payment_attempts a ON a.id = r.attempt_id JOIN orders o ON o.id = a.order_id
         WHERE r.id = $1",
        refund_id
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    let repay = Repay {
        payment,
        capture: sold.capture_id,
        currency: paid.currency,
        refund_id,
        amount_minor: r.amount_minor,
        order_number: sold.number,
        recorded_at: sold.created_at,
    };
    // A refund the provider already knows (a lost response) is reconciled instead of being sent
    // again: Stripe's idempotency keys expire after 24 hours, our id on the refund does not.
    let known = connection.find_refund(db, tenant_id, &repay).await?;
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let r = refund_row(&mut tx, refund_id).await?;
    tx.commit().await?;
    if known.is_none() && r.provider_ref.is_some() {
        return Ok(r);
    }
    // The API call runs outside any transaction; the refund id makes a repeat idempotent.
    let result = match known {
        Some(found) => Ok(found),
        None if !send_unknown => return Ok(r),
        None if !part_may_go(db, tenant_id, refund_id).await? => {
            let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
            return refund_row(&mut tx, refund_id).await;
        }
        None => connection.refund(db, tenant_id, &repay).await,
    };
    let name = provider.name();
    let (status, provider_ref, outcome) = match result {
        Ok(Sent::Accepted(Payout { reference, status })) => (status, Some(reference), Ok(())),
        Ok(Sent::Refused(detail)) => {
            tracing::warn!(refund = %refund_id, name, detail, "the provider rejected the refund");
            (
                RefundStatus::Failed,
                None,
                Err(Error::Conflict {
                    code: "refund_rejected",
                    detail: "the payment provider rejected the refund".into(),
                }),
            )
        }
        Ok(Sent::NoBalance) => {
            tracing::warn!(refund = %refund_id, name, "the balance is too low for the refund");
            (
                RefundStatus::Failed,
                None,
                Err(Error::Conflict {
                    code: "refund_no_balance",
                    detail: format!("the balance at {name} is too low for the refund"),
                }),
            )
        }
        Ok(Sent::No(code)) => {
            tracing::warn!(refund = %refund_id, name, code, "the provider rejected the refund");
            let detail = format!("{name} refused the refund");
            let no = Error::Conflict { code, detail };
            (RefundStatus::Failed, None, Err(no))
        }
        Ok(Sent::LookThere) => {
            let ask = Error::Conflict {
                code: "refund_look_there",
                detail: format!("{name} no longer shows whether the refund was made"),
            };
            (RefundStatus::Pending, None, Err(ask))
        }
        Ok(Sent::JustAsked) => {
            let wait = Error::Conflict {
                code: "refund_sent_just_now",
                detail: format!("{name} was asked a moment ago and has not answered yet"),
            };
            (RefundStatus::Pending, None, Err(wait))
        }
        Err(e) => {
            tracing::warn!(refund = %refund_id, name, error = %e, "refund outcome unknown");
            (
                RefundStatus::Pending,
                None,
                Err(Error::Unavailable(format!(
                    "the refund is pending: retry it, or wait for {name}'s confirmation"
                ))),
            )
        }
    };
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let mut order = orders::lock(&mut tx, r.order_id).await?;
    // Only a still-pending row moves: a webhook may have reconciled it meanwhile.
    sqlx::query!(
        "UPDATE refunds SET status = $2, provider_ref = coalesce(provider_ref, $3),
             updated_at = now()
         WHERE id = $1 AND status = 'pending'",
        refund_id,
        status.as_str(),
        provider_ref
    )
    .execute(&mut *tx)
    .await?;
    settle_refunds(&mut tx, &mut order, provider.as_str()).await?;
    if provider == ProviderKind::Gopay {
        gopay::refunds::plan_questions(&mut tx, r.attempt_id).await?;
    }
    let out = refund_row(&mut tx, refund_id).await?;
    tx.commit().await?;
    outcome.map(|()| out)
}

/// Derives the order's payment state from the refund ledger (under the order lock):
/// returning a duplicate or late payment leaves the order's payment as it is (A10).
pub(crate) async fn settle_refunds(
    tx: &mut TenantTx,
    order: &mut orders::OrderRow,
    actor: &str,
) -> Result<(), Error> {
    let mut kept = refundable(tx, &[order.id]).await?;
    kept.retain(|p| p.retained);
    if kept.is_empty() {
        return Ok(());
    }
    let refunded: i64 = kept.iter().map(|p| p.refunded).sum();
    let limit: i64 = kept.iter().map(Refundable::limit).sum();
    // Both directions: a refund that failed after it counted puts the state back.
    let reversed = match (order.payment_status.as_str(), refunded) {
        ("refunded" | "partially_refunded", r) if r <= 0 => {
            Some(PaymentCommand::RefundReversed { none_left: true })
        }
        ("refunded", r) if r < limit => Some(PaymentCommand::RefundReversed { none_left: false }),
        _ => None,
    };
    if let Some(command) = reversed {
        orders::apply_payment(tx, order, command, actor).await?;
        return Ok(());
    }
    if refunded <= 0 {
        return Ok(());
    }
    let full = refunded >= limit;
    let target = if full {
        "refunded"
    } else {
        "partially_refunded"
    };
    if order.payment_status != target
        && matches!(order.payment_status.as_str(), "paid" | "partially_refunded")
    {
        orders::apply_payment(tx, order, PaymentCommand::Refund { full }, actor).await?;
        // Analytics and outbound webhooks (WP14) net refunds from here.
        platform::queue::publish(
            &mut **tx,
            orders::REFUNDED_EVENT,
            &json!({ "order_id": order.id, "number": order.number.to_string(),
                     "total_minor": order.total_minor, "currency": order.currency,
                     "refunded_minor": refunded, "full": full }),
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_signatures_verify_and_expire() {
        let g = FakeGateway::new(b"secret".to_vec());
        let now = Utc::now();
        let body = br#"{"id":"x"}"#;
        let sig = g.sign(body, now).unwrap();
        assert!(g.verify(&sig, body, now).is_ok());
        assert!(g.verify(&sig, br#"{"id":"y"}"#, now).is_err(), "tampered");
        assert!(
            FakeGateway::new(b"other".to_vec())
                .verify(&sig, body, now)
                .is_err(),
            "wrong key"
        );
        assert!(
            g.verify(&sig, body, now + Duration::seconds(301)).is_err(),
            "stale"
        );
        for junk in ["", "t=1", "v1=00", "t=x,v1=zz"] {
            assert!(g.verify(junk, body, now).is_err(), "{junk}");
        }
    }

    #[test]
    fn only_methods_that_move_real_money_are_not_a_test() {
        let with_stripe = |mode| Payments {
            stripe: Some(stripe::Stripe::new(
                &platform::config::StripeConfig {
                    mode,
                    api_url: "https://api.stripe.com".parse().unwrap(),
                    secret_key: "sk".into(),
                    publishable_key: None,
                    webhook_secret: "whsec".into(),
                },
                reqwest::Client::new(),
            )),
            ..Payments::default()
        };
        use platform::config::StripeMode::{Live, Simulator, Test};
        assert!(!with_stripe(Live).is_test(MethodKind::Stripe));
        assert!(with_stripe(Test).is_test(MethodKind::Stripe));
        assert!(with_stripe(Simulator).is_test(MethodKind::Stripe));
        let none = Payments::default();
        assert!(none.is_test(MethodKind::Fake));
        assert!(!none.is_test(MethodKind::Cod));
        assert!(!none.is_test(MethodKind::BankTransfer));
        assert!(
            !none.is_test(MethodKind::Payu),
            "an order paid before the provider was switched off stays real"
        );
    }

    #[test]
    fn availability_and_timeouts() {
        let none = Payments::default();
        assert!(!none.available(MethodKind::Fake));
        assert!(none.available(MethodKind::Cod));
        assert!(!none.available(MethodKind::Stripe));
        let fake = Payments {
            fake: Some(FakeGateway::new(b"k".to_vec())),
            ..Payments::default()
        };
        assert!(fake.available(MethodKind::Fake));
        assert_eq!(
            MethodKind::BankTransfer.default_timeout_minutes(),
            Some(10_080)
        );
        assert_eq!(MethodKind::Cod.default_timeout_minutes(), None);
        let input = PaymentMethodInput {
            enabled: Some(true),
            timeout_minutes: Some(Some(30)),
            position: Some(0),
            ..Default::default()
        };
        assert!(input.validate(MethodKind::Fake).is_ok());
        assert!(input.validate(MethodKind::Cod).is_err());
    }

    #[tokio::test]
    async fn fake_init_returns_to_the_order_page_only() {
        let g = FakeGateway::new(b"k".to_vec());
        let id = Uuid::nil();
        let mut req = AttemptInit {
            attempt_id: id,
            amount_minor: 100,
            currency: "CZK".into(),
            return_path: format!("/o/{}", "a".repeat(64)),
        };
        let i = g.init(&req).await.unwrap();
        assert_eq!(
            i.action,
            NextAction::Redirect {
                url: format!("/_p/fake-pay/{id}?return=/o/{}", "a".repeat(64))
            }
        );
        req.return_path = "https://evil.example/".into();
        let i = g.init(&req).await.unwrap();
        assert_eq!(
            i.action,
            NextAction::Redirect {
                url: format!("/_p/fake-pay/{id}")
            }
        );
    }
}
