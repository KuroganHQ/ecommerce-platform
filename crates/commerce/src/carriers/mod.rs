//! Carrier integrations (spec §10.5): Packeta (REST/XML API), PPL (CPL API, OAuth client
//! credentials) and GLS (MyGLS): shipment creation with the label PDF, tracking, and Packeta pickup-point
//! validation. Credentials are per tenant, sealed with `SecretBox` (AAD
//! `carrier:<tenant>:<carrier>`) and never returned by the API.
//!
//! The endpoints are platform configuration (`PACKETA_API_URL`, `PPL_API_URL`, `GLS_API_URL`), never tenant
//! input, so the plain HTTP client is used (not the SSRF-safe fetcher); locally they point to
//! `apps/mocks`, which serves the same request/response shapes.

pub mod gls;
pub mod packeta;
pub mod ppl;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::crypto::SecretBox;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit;
use crate::content::legal::LegalEntity;
use crate::markets::invalid;
use crate::money::Currency;
use crate::shipping;

/// Per carrier API call.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(20);
/// Label PDFs larger than this are refused (a label is a few kB).
pub(crate) const MAX_LABEL_BYTES: usize = 5 * 1024 * 1024;

/// One account field of a module. Its name and help are translations by `key`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct Field {
    pub key: &'static str,
    pub kind: FieldKind,
    /// Stored encrypted and never returned; sent empty, the stored value stays.
    pub secret: bool,
    pub required: bool,
    pub min_length: usize,
    pub max_length: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Text,
    Password,
    Country,
}

pub(crate) const SENDER_LABEL: Field = Field {
    key: "sender_label",
    kind: FieldKind::Text,
    secret: false,
    required: true,
    min_length: 1,
    max_length: 100,
};

pub struct Module {
    pub key: &'static str,
    pub services: &'static [shipping::Carrier],
    pub countries: &'static [&'static str],
    pub currencies: &'static [Currency],
    pub fields: &'static [Field],
    pub test_mode: bool,
    pub(crate) normalize: fn(&mut Settings) -> Result<(), Error>,
    pub(crate) public_key: fn(&Settings) -> Option<String>,
}

#[derive(Clone, Default)]
pub struct Settings(BTreeMap<String, String>);

impl Settings {
    pub(crate) fn get(&self, key: &str) -> &str {
        self.0.get(key).map_or("", String::as_str)
    }

    pub(crate) fn set(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Settings(..)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CarrierKind {
    Packeta,
    Ppl,
    Gls,
}

impl CarrierKind {
    pub const ALL: [Self; 3] = [Self::Packeta, Self::Ppl, Self::Gls];

    pub fn module(self) -> &'static Module {
        match self {
            Self::Packeta => &packeta::MODULE,
            Self::Ppl => &ppl::MODULE,
            Self::Gls => &gls::MODULE,
        }
    }

    pub(crate) fn labels_once(self) -> bool {
        match self {
            Self::Packeta | Self::Ppl => false,
            Self::Gls => true,
        }
    }

    pub(crate) fn delivers_to(self, country: &str) -> bool {
        match self {
            Self::Packeta | Self::Ppl => true,
            Self::Gls => self.module().countries.contains(&country),
        }
    }

    pub(crate) fn collects(self, country: &str, currency: &str) -> bool {
        match self {
            Self::Packeta | Self::Ppl => true,
            Self::Gls => gls::cash_currency(country) == currency,
        }
    }

    pub fn as_str(self) -> &'static str {
        self.module().key
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == s)
    }

    pub fn of(method: shipping::Carrier) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|c| c.module().services.contains(&method))
    }
}

/// PPL access tokens per credential (SHA-256 of client id + secret), with their expiry. Keyed
/// by the whole credential: a tenant that knows another's client id but not its secret never
/// gets that tenant's token.
type TokenCache = HashMap<Vec<u8>, (String, DateTime<Utc>)>;

/// Endpoints and shared state (the PPL token cache).
#[derive(Clone)]
pub struct Carriers {
    pub http: reqwest::Client,
    pub packeta_url: String,
    pub packeta_validate_url: String,
    pub ppl_url: String,
    pub gls_url: String,
    /// `SECRETS_KEY`; without it no credentials can be stored or used.
    pub secrets: Option<Arc<SecretBox>>,
    ppl_tokens: Arc<Mutex<TokenCache>>,
}

impl std::fmt::Debug for Carriers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Carriers")
            .field("packeta_url", &self.packeta_url)
            .field("ppl_url", &self.ppl_url)
            .field("gls_url", &self.gls_url)
            .field("secrets", &self.secrets.is_some())
            .finish_non_exhaustive()
    }
}

impl Carriers {
    /// The client follows no redirects: every URL called is platform configuration or checked
    /// against it (the PPL label URL).
    pub fn new(
        packeta_url: String,
        packeta_validate_url: String,
        ppl_url: String,
        gls_url: String,
        secrets: Option<Arc<SecretBox>>,
    ) -> Result<Self, Error> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| Error::Internal(format!("carrier HTTP client: {e}")))?;
        Ok(Self {
            http,
            packeta_url,
            packeta_validate_url,
            ppl_url: ppl_url.trim_end_matches('/').to_owned(),
            gls_url,
            secrets,
            ppl_tokens: Arc::default(),
        })
    }

    fn secrets(&self) -> Result<&SecretBox, Error> {
        self.secrets.as_deref().ok_or_else(|| {
            Error::Unavailable(
                "SECRETS_KEY is not configured: carrier credentials are unusable".into(),
            )
        })
    }

    fn token_key(client_id: &str, secret: &str) -> Vec<u8> {
        use sha2::{Digest, Sha256};
        Sha256::digest(format!("{client_id}\0{secret}").as_bytes()).to_vec()
    }

    /// A cached PPL token for exactly these client credentials.
    pub(crate) fn cached_ppl_token(&self, client_id: &str, secret: &str) -> Option<String> {
        let tokens = self.ppl_tokens.lock().ok()?;
        tokens
            .get(&Self::token_key(client_id, secret))
            .filter(|(_, until)| *until > Utc::now())
            .map(|(t, _)| t.clone())
    }

    pub(crate) fn store_ppl_token(
        &self,
        client_id: &str,
        secret: &str,
        token: String,
        until: DateTime<Utc>,
    ) {
        if let Ok(mut tokens) = self.ppl_tokens.lock() {
            // ponytail: unbounded only in theory (one entry per configured PPL credential).
            tokens.insert(Self::token_key(client_id, secret), (token, until));
        }
    }
}

// ---------------------------------------------------------------------------------------
// Accounts

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckResult {
    Passed,
    /// The carrier answered that it does not accept the account.
    Refused,
    /// The carrier gave no usable answer.
    Unreachable,
}

impl CheckResult {
    fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Refused => "refused",
            Self::Unreachable => "unreachable",
        }
    }

    fn parse(s: &str) -> Result<Self, Error> {
        [Self::Passed, Self::Refused, Self::Unreachable]
            .into_iter()
            .find(|r| r.as_str() == s)
            .ok_or_else(|| Error::Internal(format!("unknown check result {s}")))
    }
}

/// The last connection check of the stored account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AccountCheck {
    pub result: CheckResult,
    pub at: DateTime<Utc>,
}

fn aad(tenant: Uuid, carrier: CarrierKind) -> Vec<u8> {
    format!("carrier:{tenant}:{}", carrier.as_str()).into_bytes()
}

pub(crate) fn refused(field: &str, detail: impl Into<String>) -> Error {
    invalid("invalid_carrier_account", detail).in_field(field)
}

fn settings_from(
    module: &Module,
    mut values: BTreeMap<String, String>,
    stored: &Settings,
) -> Result<Settings, Error> {
    let mut settings = Settings::default();
    for f in module.fields {
        let sent = values.remove(f.key).unwrap_or_default();
        let mut value = sent.trim();
        if value.is_empty() && f.secret {
            value = stored.get(f.key);
        }
        if value.is_empty() && !f.required {
            continue;
        }
        if !(f.min_length..=f.max_length).contains(&value.chars().count()) {
            return Err(refused(
                f.key,
                format!("{}-{} characters", f.min_length, f.max_length),
            ));
        }
        settings.set(f.key, value.to_owned());
    }
    if let Some(key) = values.keys().next() {
        return Err(invalid(
            "invalid_carrier_account",
            format!("{key}: not a field of this carrier"),
        ));
    }
    (module.normalize)(&mut settings)?;
    Ok(settings)
}

pub async fn configure(
    tx: &mut TenantTx,
    carriers: &Carriers,
    actor: &str,
    carrier: CarrierKind,
    values: BTreeMap<String, String>,
) -> Result<(), Error> {
    let module = carrier.module();
    let keeps_a_secret = module
        .fields
        .iter()
        .any(|f| f.secret && values.get(f.key).is_none_or(|v| v.trim().is_empty()));
    let stored = match stored_for_update(tx, carrier).await? {
        Some(s) if keeps_a_secret => s.open(tx.tenant_id(), carriers, carrier)?,
        _ => Settings::default(),
    };
    let mut settings = settings_from(module, values, &stored)?;
    let public_key = (module.public_key)(&settings);
    let sender_label = settings.0.remove(SENDER_LABEL.key).unwrap_or_default();
    let sealed = serde_json::to_vec(&HashMap::from([(format!("{carrier:?}"), settings.0)]))
        .map_err(|e| Error::Internal(e.to_string()))?;
    let sealed = carriers
        .secrets()?
        .seal(&sealed, &aad(tx.tenant_id(), carrier));
    sqlx::query!(
        "INSERT INTO carrier_accounts (tenant_id, carrier, credentials, public_key, sender_label,
             updated_by)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (tenant_id, carrier) DO UPDATE SET credentials = EXCLUDED.credentials,
             public_key = EXCLUDED.public_key, sender_label = EXCLUDED.sender_label,
             updated_by = EXCLUDED.updated_by, updated_at = now(),
             check_result = NULL, checked_at = NULL",
        tx.tenant_id(),
        module.key,
        sealed,
        public_key,
        sender_label,
        actor
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "carrier_account.updated",
        "carrier_account",
        Some(module.key),
        &json!({ "carrier": carrier, "sender_label": sender_label }),
    )
    .await?;
    Ok(())
}

pub async fn remove(tx: &mut TenantTx, actor: &str, carrier: CarrierKind) -> Result<(), Error> {
    sqlx::query!(
        "DELETE FROM carrier_accounts WHERE carrier = $1",
        carrier.as_str()
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query!(
        "DELETE FROM enabled_carriers WHERE carrier = $1",
        carrier.as_str()
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "carrier_account.removed",
        "carrier_account",
        Some(carrier.as_str()),
        &json!({ "carrier": carrier }),
    )
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Account {
    pub carrier: CarrierKind,
    settings: Settings,
}

struct Stored {
    credentials: Vec<u8>,
    sender_label: String,
    check_result: Option<String>,
}

impl Stored {
    fn open(
        &self,
        tenant: Uuid,
        carriers: &Carriers,
        carrier: CarrierKind,
    ) -> Result<Settings, Error> {
        let plain = carriers
            .secrets()?
            .open(&self.credentials, &aad(tenant, carrier))
            .map_err(|e| Error::Internal(e.to_string()))?;
        let secrets: HashMap<String, BTreeMap<String, String>> =
            serde_json::from_slice(&plain).map_err(|e| Error::Internal(e.to_string()))?;
        let mut settings = Settings(secrets.into_values().flatten().collect());
        settings.set(SENDER_LABEL.key, self.sender_label.clone());
        Ok(settings)
    }
}

async fn stored(tx: &mut TenantTx, carrier: CarrierKind) -> Result<Option<Stored>, Error> {
    Ok(sqlx::query_as!(
        Stored,
        "SELECT credentials, sender_label, check_result FROM carrier_accounts
         WHERE carrier = $1",
        carrier.as_str()
    )
    .fetch_optional(&mut **tx)
    .await?)
}

async fn stored_for_update(
    tx: &mut TenantTx,
    carrier: CarrierKind,
) -> Result<Option<Stored>, Error> {
    Ok(sqlx::query_as!(
        Stored,
        "SELECT credentials, sender_label, check_result FROM carrier_accounts
         WHERE carrier = $1 FOR UPDATE",
        carrier.as_str()
    )
    .fetch_optional(&mut **tx)
    .await?)
}

fn not_configured(carrier: CarrierKind) -> Error {
    Error::Conflict {
        code: "carrier_not_configured",
        detail: format!("set up the {} account first", carrier.as_str()),
    }
}

/// The tenant's account for `carrier`. `409 carrier_not_configured` without one.
pub async fn account(
    tx: &mut TenantTx,
    carriers: &Carriers,
    carrier: CarrierKind,
) -> Result<Account, Error> {
    let stored = stored(tx, carrier)
        .await?
        .ok_or_else(|| not_configured(carrier))?;
    Ok(Account {
        carrier,
        settings: stored.open(tx.tenant_id(), carriers, carrier)?,
    })
}

pub async fn check(
    db: &sqlx::PgPool,
    carriers: &Carriers,
    tenant_id: Uuid,
    carrier: CarrierKind,
) -> Result<CheckResult, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let stored = stored(&mut tx, carrier)
        .await?
        .ok_or_else(|| not_configured(carrier))?;
    tx.commit().await?;
    let settings = stored.open(tenant_id, carriers, carrier)?;
    let result = match carriers.check(carrier, &settings).await {
        Ok(()) => CheckResult::Passed,
        Err(Error::Validation { .. }) => CheckResult::Refused,
        Err(Error::Unavailable(_)) => CheckResult::Unreachable,
        Err(e) => return Err(e),
    };
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let same_account = sqlx::query!(
        "UPDATE carrier_accounts SET check_result = $3, checked_at = now()
         WHERE carrier = $1 AND credentials = $2",
        carrier.as_str(),
        stored.credentials,
        result.as_str()
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    tx.commit().await?;
    if !same_account {
        return Err(Error::Conflict {
            code: "carrier_account_changed",
            detail: "the account changed during the check; check it again".into(),
        });
    }
    Ok(result)
}

pub async fn enabled(tx: &mut TenantTx) -> Result<Vec<CarrierKind>, Error> {
    let keys = sqlx::query_scalar!("SELECT carrier FROM enabled_carriers")
        .fetch_all(&mut **tx)
        .await?;
    Ok(keys.iter().filter_map(|key| known(key)).collect())
}

pub async fn set_enabled(
    tx: &mut TenantTx,
    actor: &str,
    carrier: CarrierKind,
    on: bool,
) -> Result<(), Error> {
    if enabled(tx).await?.contains(&carrier) == on {
        return Ok(());
    }
    if on {
        let account = stored_for_update(tx, carrier)
            .await?
            .ok_or_else(|| not_configured(carrier))?;
        if account.check_result.as_deref() != Some(CheckResult::Passed.as_str()) {
            return Err(Error::Conflict {
                code: "carrier_not_checked",
                detail: "check the connection of the present account first".into(),
            });
        }
        sqlx::query!(
            "INSERT INTO enabled_carriers (tenant_id, carrier) VALUES ($1, $2)
             ON CONFLICT DO NOTHING",
            tx.tenant_id(),
            carrier.as_str()
        )
        .execute(&mut **tx)
        .await?;
    } else {
        sqlx::query!(
            "DELETE FROM enabled_carriers WHERE carrier = $1",
            carrier.as_str()
        )
        .execute(&mut **tx)
        .await?;
    }
    audit::record(
        tx,
        actor,
        if on {
            "carrier_account.switched_on"
        } else {
            "carrier_account.switched_off"
        },
        "carrier_account",
        Some(carrier.as_str()),
        &json!({ "carrier": carrier }),
    )
    .await?;
    Ok(())
}

/// The check of each stored account, and its values that are not secret.
pub async fn states(
    tx: &mut TenantTx,
    carriers: Option<&Carriers>,
) -> Result<HashMap<CarrierKind, (Option<AccountCheck>, BTreeMap<String, String>)>, Error> {
    let tenant = tx.tenant_id();
    sqlx::query!(
        "SELECT carrier, credentials, sender_label, check_result, checked_at
         FROM carrier_accounts"
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .filter_map(|r| known(&r.carrier).map(|carrier| (carrier, r)))
    .map(|(carrier, r)| {
        let check = match (r.check_result, r.checked_at) {
            (Some(result), Some(at)) => Some(AccountCheck {
                result: CheckResult::parse(&result)?,
                at,
            }),
            _ => None,
        };
        let stored = Stored {
            credentials: r.credentials,
            sender_label: r.sender_label,
            check_result: None,
        };
        let mut settings = carriers
            .and_then(|c| {
                let opened = stored.open(tenant, c, carrier);
                opened
                    .inspect_err(|e| tracing::warn!(?carrier, error = %e, "account not shown"))
                    .ok()
            })
            .unwrap_or_default();
        settings.set(SENDER_LABEL.key, stored.sender_label);
        let shown = |key: &str| {
            let mut fields = carrier.module().fields.iter();
            fields.any(|f| f.key == key && !f.secret)
        };
        settings.0.retain(|key, _| shown(key));
        Ok((carrier, (check, settings.0)))
    })
    .collect()
}

/// The tenant's Packeta widget key, if configured.
pub async fn packeta_public_key(tx: &mut TenantTx) -> Result<Option<String>, Error> {
    Ok(
        sqlx::query_scalar!("SELECT public_key FROM carrier_accounts WHERE carrier = 'packeta'")
            .fetch_optional(&mut **tx)
            .await?
            .flatten(),
    )
}

// ---------------------------------------------------------------------------------------
// Shipments and tracking

/// What a carrier needs to create a shipment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShipmentRequest {
    pub shipment_id: Uuid,
    pub sender: LegalEntity,
    /// The order number (the carrier's reference, the COD variable symbol).
    pub reference: String,
    pub recipient_name: String,
    pub company: Option<String>,
    pub email: String,
    pub phone: Option<String>,
    pub street: String,
    pub city: String,
    pub postal_code: String,
    /// ISO alpha-2.
    pub country: String,
    /// Packeta pickup point id (pickup delivery).
    pub pickup_point: Option<String>,
    /// Cash on delivery amount (minor units, order currency).
    pub cod_minor: Option<i64>,
    pub value_minor: i64,
    pub currency: String,
    pub weight_g: i64,
}

/// A shipment the carrier accepted (phase 1). Persisted before the label is fetched, so a
/// failure afterwards resumes instead of creating a second shipment. PPL answers
/// asynchronously: its reference is the batch (`batch:/shipment/batch/<id>`) until the label
/// phase learns the shipment number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announced {
    pub carrier_ref: String,
    pub tracking_number: Option<String>,
    pub tracking_url: Option<String>,
}

/// The label of an announced shipment (phase 2), with its final references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub carrier_ref: String,
    pub tracking_number: String,
    pub tracking_url: String,
    pub pdf: Vec<u8>,
}

/// A carrier's tracking state mapped onto ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tracked {
    /// Data received, not handed over yet.
    Announced,
    /// The carrier has the parcel.
    InTransit,
    Delivered,
    /// On the way back to the sender, or back.
    Returned,
    Cancelled,
}

impl Carriers {
    async fn check(&self, carrier: CarrierKind, settings: &Settings) -> Result<(), Error> {
        match carrier {
            CarrierKind::Packeta => packeta::check(self, settings).await,
            CarrierKind::Ppl => ppl::check(self, settings).await,
            CarrierKind::Gls => gls::check(self, settings).await,
        }
    }

    /// Phase 1: announces the shipment. `Err(Validation)`: the carrier refused it (nothing
    /// exists there); any other error leaves the outcome unknown.
    pub async fn announce(
        &self,
        account: &Account,
        method: shipping::Carrier,
        req: &ShipmentRequest,
    ) -> Result<Announced, Error> {
        match account.carrier {
            CarrierKind::Packeta => packeta::announce(self, &account.settings, method, req).await,
            CarrierKind::Ppl => ppl::announce(self, &account.settings, req).await,
            CarrierKind::Gls => gls::announce(self, &account.settings, req).await,
        }
    }

    /// Phase 2: the label (and final references) of an announced shipment; repeatable.
    pub async fn label(&self, account: &Account, announced: &Announced) -> Result<Label, Error> {
        match account.carrier {
            CarrierKind::Packeta => packeta::label(self, &account.settings, announced).await,
            CarrierKind::Ppl => ppl::label(self, &account.settings, announced).await,
            CarrierKind::Gls => gls::label(self, &account.settings, announced).await,
        }
    }

    pub async fn delete(&self, account: &Account, carrier_ref: &str) -> Result<(), Error> {
        match account.carrier {
            CarrierKind::Packeta | CarrierKind::Ppl => Ok(()),
            CarrierKind::Gls => gls::delete(self, &account.settings, carrier_ref).await,
        }
    }

    /// The parcel's state: ours + the carrier's text.
    pub async fn track(
        &self,
        account: &Account,
        carrier_ref: &str,
        number: Option<&str>,
    ) -> Result<(Tracked, String), Error> {
        match account.carrier {
            CarrierKind::Packeta => packeta::track(self, &account.settings, carrier_ref).await,
            CarrierKind::Ppl => ppl::track(self, &account.settings, carrier_ref).await,
            CarrierKind::Gls => gls::track(self, &account.settings, number).await,
        }
    }
}

fn known(key: &str) -> Option<CarrierKind> {
    let carrier = CarrierKind::parse(key);
    if carrier.is_none() {
        tracing::warn!(key, "stored carrier is not known to this version");
    }
    carrier
}

/// Reads a response body up to `max` bytes (larger answers are refused while streaming, never
/// buffered whole).
pub(crate) async fn read_capped(
    carrier: &str,
    mut res: reqwest::Response,
    max: usize,
) -> Result<Vec<u8>, Error> {
    if res.content_length().is_some_and(|n| n > max as u64) {
        return Err(unavailable(carrier, "response too large"));
    }
    let mut out = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|e| unavailable(carrier, e))? {
        if out.len() + chunk.len() > max {
            return Err(unavailable(carrier, "response too large"));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Minor units as a decimal string (`12900` → `129.00`).
pub(crate) fn decimal(minor: i64) -> String {
    let sign = if minor < 0 { "-" } else { "" };
    let abs = minor.unsigned_abs();
    format!("{sign}{}.{:02}", abs / 100, abs % 100)
}

/// Upstream failures: a rejection is the merchant's to fix (`422 carrier_rejected`), anything
/// else is transient (`503`).
pub(crate) fn rejected(carrier: &str, detail: impl Into<String>) -> Error {
    let detail: String = detail.into();
    Error::Validation {
        code: "carrier_rejected",
        detail: format!(
            "{carrier}: {}",
            detail.chars().take(300).collect::<String>()
        ),
    }
}

pub(crate) fn unavailable(carrier: &str, e: impl std::fmt::Display) -> Error {
    Error::Unavailable(format!("{carrier} is unavailable: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals() {
        assert_eq!(decimal(12_900), "129.00");
        assert_eq!(decimal(5), "0.05");
        assert_eq!(decimal(-150), "-1.50");
    }

    fn codes<T: utoipa::PartialSchema>() -> Vec<String> {
        let schema = serde_json::to_value(T::schema()).unwrap();
        serde_json::from_value(schema["enum"].clone()).unwrap()
    }

    #[test]
    fn every_service_code_but_personal_pickup_belongs_to_one_carrier() {
        for code in codes::<shipping::Carrier>() {
            let service = shipping::Carrier::parse(&code).unwrap();
            assert_eq!(service.as_str(), code);
            let owners: Vec<_> = CarrierKind::ALL
                .into_iter()
                .filter(|c| c.module().services.contains(&service))
                .collect();
            if service == shipping::Carrier::PersonalPickup {
                assert!(owners.is_empty());
            } else {
                assert_eq!(owners.len(), 1, "{code}: {owners:?}");
                assert!(code.starts_with(owners[0].as_str()), "{code}");
            }
        }
    }

    #[test]
    fn every_carrier_is_listed_and_names_its_sender() {
        for key in codes::<CarrierKind>() {
            let carrier = CarrierKind::parse(&key).unwrap_or_else(|| panic!("{key}: not in ALL"));
            let module = carrier.module();
            assert!(
                module.fields.contains(&SENDER_LABEL),
                "{key}: its account needs a sender"
            );
            for other in CarrierKind::ALL {
                assert!(
                    other == carrier || !other.as_str().starts_with(&key),
                    "{key} starts {other:?}"
                );
            }
        }
    }

    #[test]
    fn ppl_tokens_are_cached_per_whole_credential() {
        let c = Carriers::new(
            "http://p".into(),
            "http://v".into(),
            "http://ppl".into(),
            "http://gls".into(),
            None,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let until = Utc::now() + chrono::Duration::minutes(5);
        c.store_ppl_token("shared-id", "secret-of-a", "token-a".into(), until);
        assert_eq!(
            c.cached_ppl_token("shared-id", "secret-of-a").as_deref(),
            Some("token-a")
        );
        // Another tenant with the same client id but not the secret gets nothing.
        assert_eq!(c.cached_ppl_token("shared-id", "guessed-secret"), None);
    }
}
