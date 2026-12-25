//! Carrier integrations (spec §10.5): Packeta (REST/XML API) and PPL (CPL API, OAuth client
//! credentials): shipment creation with the label PDF, tracking, and Packeta pickup-point
//! validation. Credentials are per tenant, sealed with `SecretBox` (AAD
//! `carrier:<tenant>:<carrier>`) and never returned by the API.
//!
//! A carrier is one module here: its line in `carrier_kinds!`, the `Module` it describes itself
//! with, and its `check`, `announce`, `label` and `track`.
//!
//! The endpoints are platform configuration (`PACKETA_API_URL`, `PPL_API_URL`), never tenant
//! input, so the plain HTTP client is used (not the SSRF-safe fetcher); locally they point to
//! `apps/mocks`, which serves the same request/response shapes.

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
}

/// The name the shop is known by on labels.
pub(crate) const SENDER_LABEL: Field = Field {
    key: "sender_label",
    kind: FieldKind::Text,
    secret: false,
    required: true,
    min_length: 1,
    max_length: 100,
};

/// What a carrier says about itself.
pub struct Module {
    pub key: &'static str,
    pub services: &'static [shipping::Carrier],
    pub countries: &'static [&'static str],
    pub currencies: &'static [Currency],
    pub fields: &'static [Field],
    pub test_mode: bool,
    /// The carrier's own rule for values that fit their fields: normalizes them, or says what
    /// is wrong.
    pub(crate) accept: fn(&mut Settings) -> Result<(), &'static str>,
    /// The key browsers may see, for a carrier with a widget.
    pub(crate) public_key: fn(&Settings) -> Option<String>,
}

/// The values of an account by field key, secrets included.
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

macro_rules! carrier_kinds {
    ($($kind:ident => $module:ident,)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum CarrierKind { $($kind),+ }

        impl CarrierKind {
            pub const ALL: &'static [Self] = &[$(Self::$kind),+];

            pub fn module(self) -> &'static Module {
                match self { $(Self::$kind => &$module::MODULE),+ }
            }

            pub fn as_str(self) -> &'static str {
                self.module().key
            }

            fn parse(s: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|c| c.as_str() == s)
            }

            /// The carrier behind a shipping method (`None`: personal pickup).
            pub fn of(method: shipping::Carrier) -> Option<Self> {
                Self::ALL.iter().copied().find(|c| c.module().services.contains(&method))
            }

            async fn check(self, c: &Carriers, s: &Settings) -> Result<(), Error> {
                match self { $(Self::$kind => $module::check(c, s).await),+ }
            }

            async fn announce(
                self,
                c: &Carriers,
                s: &Settings,
                method: shipping::Carrier,
                req: &ShipmentRequest,
            ) -> Result<Announced, Error> {
                match self { $(Self::$kind => $module::announce(c, s, method, req).await),+ }
            }

            async fn label(self, c: &Carriers, s: &Settings, a: &Announced) -> Result<Label, Error> {
                match self { $(Self::$kind => $module::label(c, s, a).await),+ }
            }

            async fn track(
                self,
                c: &Carriers,
                s: &Settings,
                carrier_ref: &str,
            ) -> Result<(Tracked, String), Error> {
                match self { $(Self::$kind => $module::track(c, s, carrier_ref).await),+ }
            }
        }
    };
}

carrier_kinds! {
    Packeta => packeta,
    Ppl => ppl,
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
    /// `SECRETS_KEY`; without it no credentials can be stored or used.
    pub secrets: Option<Arc<SecretBox>>,
    ppl_tokens: Arc<Mutex<TokenCache>>,
}

impl std::fmt::Debug for Carriers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Carriers")
            .field("packeta_url", &self.packeta_url)
            .field("ppl_url", &self.ppl_url)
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CarrierAccount {
    pub carrier: CarrierKind,
    pub configured: bool,
    /// Packeta: the public widget/API key (first 16 characters of the API password).
    pub public_key: Option<String>,
    /// The sender name on labels (Packeta `eshop`).
    pub sender_label: Option<String>,
    pub updated_at: Option<DateTime<Utc>>,
    /// The newest label the carrier made with these credentials; absent until the first one.
    pub last_label_at: Option<DateTime<Utc>>,
}

/// Credentials to store. Packeta: `api_password`; PPL: `client_id` + `client_secret`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CarrierAccountInput {
    #[serde(default)]
    pub api_password: Option<String>,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_secret: Option<String>,
    pub sender_label: String,
}

impl CarrierAccountInput {
    pub fn into_values(self) -> BTreeMap<String, String> {
        [
            ("api_password", self.api_password),
            ("client_id", self.client_id),
            ("client_secret", self.client_secret),
            ("sender_label", Some(self.sender_label)),
        ]
        .into_iter()
        .filter_map(|(key, value)| Some((key.to_owned(), value?)))
        .collect()
    }
}

fn aad(tenant: Uuid, carrier: CarrierKind) -> Vec<u8> {
    format!("carrier:{tenant}:{}", carrier.as_str()).into_bytes()
}

pub async fn accounts(tx: &mut TenantTx) -> Result<Vec<CarrierAccount>, Error> {
    let rows = sqlx::query!(
        "SELECT carrier, public_key, settings ->> 'sender_label' AS sender_label, updated_at,
                (SELECT max(s.created_at) FROM shipments s
                 WHERE s.carrier LIKE a.carrier || '%' AND s.label_key IS NOT NULL
                   AND s.created_at >= a.updated_at) AS last_label_at
         FROM carrier_accounts a"
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(CarrierKind::ALL
        .iter()
        .map(|&c| {
            let row = rows.iter().find(|r| r.carrier == c.as_str());
            CarrierAccount {
                carrier: c,
                configured: row.is_some(),
                public_key: row.and_then(|r| r.public_key.clone()),
                sender_label: row.and_then(|r| r.sender_label.clone()),
                updated_at: row.map(|r| r.updated_at),
                last_label_at: row.and_then(|r| r.last_label_at),
            }
        })
        .collect())
}

/// Fits `values` to the module's fields. An empty secret takes its value from `stored`.
fn settings_from(
    module: &Module,
    mut values: BTreeMap<String, String>,
    stored: &Settings,
) -> Result<Settings, Error> {
    let refuse = |detail: String| invalid("invalid_carrier_account", detail);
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
            return Err(refuse(format!(
                "{}: {}-{} characters",
                f.key, f.min_length, f.max_length
            )));
        }
        settings.set(f.key, value.to_owned());
    }
    if let Some(key) = values.keys().next() {
        return Err(refuse(format!("{key}: not a field of this carrier")));
    }
    (module.accept)(&mut settings).map_err(|detail| refuse(detail.to_owned()))?;
    Ok(settings)
}

/// Stores (replaces) a carrier's account (audited; its secrets never are). A new account is
/// unchecked; whether the carrier is on does not change.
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
    let stored = match stored(tx, carrier).await? {
        Some(s) if keeps_a_secret => s.open(tx.tenant_id(), carriers, carrier)?,
        _ => Settings::default(),
    };
    let settings = settings_from(module, values, &stored)?;
    let public_key = (module.public_key)(&settings);
    let (secret, open): (BTreeMap<_, _>, BTreeMap<_, _>) = settings
        .0
        .into_iter()
        .partition(|(key, _)| module.fields.iter().any(|f| f.key == key && f.secret));
    let json = |e: serde_json::Error| Error::Internal(e.to_string());
    let plain = serde_json::to_vec(&HashMap::from([(module.key, secret)])).map_err(json)?;
    let sealed = carriers
        .secrets()?
        .seal(&plain, &aad(tx.tenant_id(), carrier));
    sqlx::query!(
        "INSERT INTO carrier_accounts (tenant_id, carrier, credentials, public_key, settings,
             updated_by)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (tenant_id, carrier) DO UPDATE SET credentials = EXCLUDED.credentials,
             public_key = EXCLUDED.public_key, settings = EXCLUDED.settings,
             updated_by = EXCLUDED.updated_by, updated_at = now(),
             check_result = NULL, checked_at = NULL",
        tx.tenant_id(),
        module.key,
        sealed,
        public_key,
        serde_json::to_value(&open).map_err(json)?,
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
        &json!({ "carrier": carrier, "sender_label": open.get("sender_label") }),
    )
    .await?;
    Ok(())
}

/// Removes a carrier's account and switches the carrier off (audited).
pub async fn remove(tx: &mut TenantTx, actor: &str, carrier: CarrierKind) -> Result<(), Error> {
    sqlx::query!(
        "WITH off AS (DELETE FROM enabled_carriers WHERE carrier = $1)
         DELETE FROM carrier_accounts WHERE carrier = $1",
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

/// A carrier account ready to call.
#[derive(Debug, Clone)]
pub struct Account {
    pub carrier: CarrierKind,
    settings: Settings,
}

struct Stored {
    credentials: Vec<u8>,
    settings: serde_json::Value,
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
        let json = |e: serde_json::Error| Error::Internal(e.to_string());
        let secrets: HashMap<String, BTreeMap<String, String>> =
            serde_json::from_slice(&plain).map_err(json)?;
        let mut all: BTreeMap<String, String> =
            serde_json::from_value(self.settings.clone()).map_err(json)?;
        all.extend(secrets.into_values().flatten());
        Ok(Settings(all))
    }
}

async fn stored(tx: &mut TenantTx, carrier: CarrierKind) -> Result<Option<Stored>, Error> {
    Ok(sqlx::query_as!(
        Stored,
        "SELECT credentials, settings, check_result FROM carrier_accounts
         WHERE carrier = $1",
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

// ---------------------------------------------------------------------------------------
// Check, on and off

/// Asks the carrier whether it accepts the stored account and records the answer.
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
    let result = match carrier.check(carriers, &settings).await {
        Ok(()) => CheckResult::Passed,
        Err(Error::Validation { .. }) => CheckResult::Refused,
        Err(Error::Unavailable(_)) => CheckResult::Unreachable,
        Err(e) => return Err(e),
    };
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let same_account = record_check(&mut tx, carrier, &stored.credentials, result).await?;
    tx.commit().await?;
    if !same_account {
        return Err(Error::Conflict {
            code: "carrier_account_changed",
            detail: "the account changed during the check; check it again".into(),
        });
    }
    Ok(result)
}

/// `credentials` is a fresh ciphertext at every save, so it names the account that was checked.
async fn record_check(
    tx: &mut TenantTx,
    carrier: CarrierKind,
    credentials: &[u8],
    result: CheckResult,
) -> Result<bool, Error> {
    let done = sqlx::query!(
        "UPDATE carrier_accounts SET check_result = $3, checked_at = now()
         WHERE carrier = $1 AND credentials = $2",
        carrier.as_str(),
        credentials,
        result.as_str()
    )
    .execute(&mut **tx)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The carriers whose shipping methods new orders are offered.
pub async fn enabled(tx: &mut TenantTx) -> Result<Vec<CarrierKind>, Error> {
    sqlx::query_scalar!("SELECT carrier FROM enabled_carriers")
        .fetch_all(&mut **tx)
        .await?
        .iter()
        .map(|c| parse_kind(c))
        .collect()
}

/// Switches a carrier on or off for new orders (audited). On needs a passed check of the
/// present account.
pub async fn set_enabled(
    tx: &mut TenantTx,
    actor: &str,
    carrier: CarrierKind,
    on: bool,
) -> Result<(), Error> {
    if enabled(tx).await?.contains(&carrier) == on {
        return Ok(());
    }
    let action = if on {
        let account = stored(tx, carrier)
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
        "carrier.switched_on"
    } else {
        sqlx::query!(
            "DELETE FROM enabled_carriers WHERE carrier = $1",
            carrier.as_str()
        )
        .execute(&mut **tx)
        .await?;
        "carrier.switched_off"
    };
    audit::record(
        tx,
        actor,
        action,
        "carrier_account",
        Some(carrier.as_str()),
        &json!({ "carrier": carrier }),
    )
    .await?;
    Ok(())
}

/// The stored check and the values that may be shown, by carrier.
pub(crate) async fn states(
    tx: &mut TenantTx,
) -> Result<HashMap<CarrierKind, (Option<AccountCheck>, BTreeMap<String, String>)>, Error> {
    sqlx::query!("SELECT carrier, settings, check_result, checked_at FROM carrier_accounts")
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .map(|r| {
            let check = match (r.check_result, r.checked_at) {
                (Some(result), Some(at)) => Some(AccountCheck {
                    result: CheckResult::parse(&result)?,
                    at,
                }),
                _ => None,
            };
            let settings = serde_json::from_value(r.settings)
                .map_err(|e| Error::Internal(format!("stored carrier settings: {e}")))?;
            Ok((parse_kind(&r.carrier)?, (check, settings)))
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
    /// Phase 1: announces the shipment. `Err(Validation)`: the carrier refused it (nothing
    /// exists there); any other error leaves the outcome unknown.
    pub async fn announce(
        &self,
        account: &Account,
        method: shipping::Carrier,
        req: &ShipmentRequest,
    ) -> Result<Announced, Error> {
        account
            .carrier
            .announce(self, &account.settings, method, req)
            .await
    }

    /// Phase 2: the label (and final references) of an announced shipment; repeatable.
    pub async fn label(&self, account: &Account, announced: &Announced) -> Result<Label, Error> {
        account
            .carrier
            .label(self, &account.settings, announced)
            .await
    }

    /// The parcel's state: ours + the carrier's text.
    pub async fn track(
        &self,
        account: &Account,
        carrier_ref: &str,
    ) -> Result<(Tracked, String), Error> {
        account
            .carrier
            .track(self, &account.settings, carrier_ref)
            .await
    }
}

/// Carrier kind from a stored name.
pub fn parse_kind(s: &str) -> Result<CarrierKind, Error> {
    CarrierKind::parse(s).ok_or_else(|| Error::Internal(format!("unknown carrier {s}")))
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

    #[test]
    fn ppl_tokens_are_cached_per_whole_credential() {
        let c = Carriers::new(
            "http://p".into(),
            "http://v".into(),
            "http://ppl".into(),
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

    /// A carrier that exists only here: its own code and one line make it a whole module.
    #[allow(dead_code)]
    mod a_further_carrier {
        use super::super::*;

        mod owl {
            use super::*;

            pub const MODULE: Module = Module {
                key: "owl",
                services: &[shipping::Carrier::PersonalPickup],
                countries: &["PL"],
                currencies: &[Currency::Pln],
                fields: &[Field {
                    key: "nest",
                    kind: FieldKind::Text,
                    secret: true,
                    required: true,
                    min_length: 2,
                    max_length: 9,
                }],
                test_mode: true,
                accept: |s| {
                    let nest = s.get("nest").to_uppercase();
                    s.set("nest", nest);
                    Ok(())
                },
                public_key: |_| None,
            };

            pub async fn check(_: &Carriers, s: &Settings) -> Result<(), Error> {
                match s.get("nest") {
                    "OAK" => Ok(()),
                    _ => Err(rejected("Owl", "no such nest")),
                }
            }

            pub async fn announce(
                _: &Carriers,
                _: &Settings,
                _: shipping::Carrier,
                _: &ShipmentRequest,
            ) -> Result<Announced, Error> {
                Err(Error::NotFound)
            }

            pub async fn label(_: &Carriers, _: &Settings, _: &Announced) -> Result<Label, Error> {
                Err(Error::NotFound)
            }

            pub async fn track(
                _: &Carriers,
                s: &Settings,
                r: &str,
            ) -> Result<(Tracked, String), Error> {
                Ok((Tracked::InTransit, format!("{r} from {}", s.get("nest"))))
            }
        }

        carrier_kinds! {
            Ppl => ppl,
            Owl => owl,
        }

        #[tokio::test]
        async fn needs_its_code_and_one_line() {
            let c = Carriers::new(String::new(), String::new(), String::new(), None).unwrap();
            let owl = CarrierKind::parse("owl").unwrap();
            assert_eq!(
                CarrierKind::of(shipping::Carrier::PersonalPickup),
                Some(owl)
            );
            let account = |nest: &str| {
                let values = BTreeMap::from([("nest".to_owned(), nest.to_owned())]);
                settings_from(owl.module(), values, &Settings::default())
            };
            assert!(account("").is_err() && account("much too long").is_err());
            let oak = account(" oak ").unwrap();
            assert!(owl.check(&c, &oak).await.is_ok());
            assert!(owl.check(&c, &account("elm").unwrap()).await.is_err());
            let (state, text) = owl.track(&c, &oak, "1").await.unwrap();
            assert_eq!((state, text.as_str()), (Tracked::InTransit, "1 from OAK"));
        }
    }
}
