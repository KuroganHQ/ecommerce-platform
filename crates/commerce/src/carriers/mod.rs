//! Carrier integrations (spec §10.5): Packeta (REST/XML API), PPL (CPL API, OAuth client
//! credentials), GLS (MyGLS), InPost (ShipX), DPD Czechia (GeoAPI) and Balíkovna (B2B-ZSK):
//! shipment creation with the label PDF, tracking, and Packeta pickup-point validation.
//! Credentials are per tenant, sealed with `SecretBox` (AAD `carrier:<tenant>:<carrier>`) and
//! never returned by the API.
//!
//! The endpoints are platform configuration (`PACKETA_API_URL`, `PPL_API_URL`, `GLS_API_URL`,
//! `INPOST_API_URL`, `DPD_CZ_API_URL`, `BALIKOVNA_API_URL`), never tenant input, so the plain
//! HTTP client is used (not the SSRF-safe fetcher); locally they point to `apps/mocks`, which
//! serves the same request/response shapes.

pub mod balikovna;
pub mod dpd_cz;
pub mod gls;
pub mod inpost;
pub mod inpost_points;
pub mod packeta;
pub mod ppl;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::crypto::SecretBox;
use platform::db::{TenantTx, tenant_tx};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::content::legal::LegalEntity;
use crate::modules::accounts::{self, refused};
use crate::money::Currency;
use crate::orders::PickupPoint;
use crate::pickup_points::{Found, Lookup, PickupPoints, Timing};
use crate::shipping::{self, PointList};

/// Per carrier API call.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(20);
/// Label PDFs larger than this are refused (a label is a few kB).
pub(crate) const MAX_LABEL_BYTES: usize = 5 * 1024 * 1024;

/// One account field of a module. Its name and help are translations by `key`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct Field {
    pub key: &'static str,
    /// Fields of one currency stand together: filled in as a whole, or left empty.
    pub group: Option<Currency>,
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
    ParcelSize,
    PaymentMethods,
    /// The cash on delivery a contract with Česká pošta has: `41`, `DU` or `none`.
    CodService,
}

pub(crate) enum TakenBack {
    Yes,
    AlreadySold,
}

pub(crate) const MAYBE_SENT: &str = "parcel_maybe_sent";

pub(crate) const PAID_LABEL_LEFT: &str = "paid_label_left_at_carrier";

pub(crate) const SENDER_LABEL: Field = Field {
    key: "sender_label",
    group: None,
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
pub struct Settings(pub(crate) BTreeMap<String, String>);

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
    Inpost,
    DpdCz,
    Balikovna,
}

impl CarrierKind {
    pub const ALL: [Self; 6] = [
        Self::Packeta,
        Self::Ppl,
        Self::Gls,
        Self::Inpost,
        Self::DpdCz,
        Self::Balikovna,
    ];

    pub fn module(self) -> &'static Module {
        match self {
            Self::Packeta => &packeta::MODULE,
            Self::Ppl => &ppl::MODULE,
            Self::Gls => &gls::MODULE,
            Self::Inpost => &inpost::MODULE,
            Self::DpdCz => &dpd_cz::MODULE,
            Self::Balikovna => &balikovna::MODULE,
        }
    }

    pub(crate) fn labels_once(self) -> bool {
        match self {
            Self::Packeta | Self::Ppl => false,
            Self::Gls | Self::Inpost | Self::DpdCz | Self::Balikovna => true,
        }
    }

    pub(crate) fn delivers_to(self, country: &str) -> bool {
        match self {
            Self::Packeta | Self::Ppl => true,
            Self::Gls | Self::Inpost | Self::DpdCz | Self::Balikovna => {
                self.module().countries.contains(&country)
            }
        }
    }

    pub(crate) fn takes_phone(self, phone: &str) -> bool {
        match self {
            Self::Packeta | Self::Ppl | Self::Gls | Self::DpdCz | Self::Balikovna => true,
            Self::Inpost => inpost::polish_phone(phone).is_some(),
        }
    }

    pub(crate) fn collects(self, country: &str, currency: &str) -> bool {
        match self {
            Self::Packeta | Self::Ppl => true,
            Self::Gls => gls::cash_currency(country) == currency,
            Self::Inpost => country == "PL" && currency == Currency::Pln.code(),
            Self::DpdCz => dpd_cz::cash_currency(country) == currency,
            Self::Balikovna => country == "CZ" && currency == Currency::Czk.code(),
        }
    }

    pub(crate) fn sells_in(self, currency: Currency) -> bool {
        match self {
            Self::Packeta | Self::Ppl | Self::Gls | Self::DpdCz | Self::Balikovna => true,
            Self::Inpost => self.module().currencies.contains(&currency),
        }
    }

    pub(crate) fn cancelled_parcel_blocks_a_new_label(self) -> bool {
        match self {
            Self::Packeta | Self::Ppl | Self::Gls => false,
            Self::Inpost | Self::DpdCz | Self::Balikovna => true,
        }
    }

    /// Its parcel counts from the print on. The others take an unprinted one back.
    pub(crate) fn forgets_an_unprinted_parcel(self) -> bool {
        match self {
            Self::Packeta | Self::Ppl | Self::Gls | Self::Inpost | Self::Balikovna => false,
            Self::DpdCz => true,
        }
    }

    pub(crate) fn mark_before_sending(self, req: &ShipmentRequest) -> Option<String> {
        match self {
            Self::Packeta | Self::Ppl | Self::Gls | Self::Inpost | Self::DpdCz => None,
            Self::Balikovna => Some(gls::reference(req)),
        }
    }

    pub(crate) fn shown_to_staff(self, carrier_ref: &str) -> &str {
        match self {
            Self::Packeta | Self::Ppl | Self::Gls | Self::Inpost | Self::DpdCz => carrier_ref,
            Self::Balikovna => balikovna::note(carrier_ref),
        }
    }

    pub(crate) fn after_a_cancellation_not_taken_back(self) -> (&'static str, &'static str) {
        match self {
            Self::Packeta | Self::Ppl | Self::Gls => (
                "parcel_left_at_carrier",
                "the carrier still has the parcel, delete it in its portal",
            ),
            Self::Inpost => (
                "cancelled_label_maybe_paid",
                "it may be paid, look at InPost before you create a new one",
            ),
            Self::DpdCz => (
                "cancelled_label_still_valid",
                "DPD cannot cancel a label, destroy it before you create a new one",
            ),
            Self::Balikovna => (
                "cancelled_label_at_post",
                "Česká pošta may still have it, cancel it in Podání Online before you create a new one",
            ),
        }
    }

    pub fn as_str(self) -> &'static str {
        self.module().key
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
    pub inpost_url: String,
    pub dpd_cz_url: String,
    pub balikovna_url: String,
    pub gls_points: Option<PickupPoints>,
    pub dpd_cz_points: Option<PickupPoints>,
    pub inpost_points: Option<inpost_points::InpostPoints>,
    pub balikovna_points: Option<PickupPoints>,
    balikovna_http: reqwest::Client,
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
            .field("inpost_url", &self.inpost_url)
            .field("dpd_cz_url", &self.dpd_cz_url)
            .field("balikovna_url", &self.balikovna_url)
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
        inpost_url: String,
        dpd_cz_url: String,
        secrets: Option<Arc<SecretBox>>,
    ) -> Result<Self, Error> {
        let client = || {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(TIMEOUT)
        };
        let failed = |e| Error::Internal(format!("carrier HTTP client: {e}"));
        let roots = reqwest::Certificate::from_pem_bundle(balikovna::ROOTS).map_err(failed)?;
        Ok(Self {
            http: client().build().map_err(failed)?,
            balikovna_http: client().tls_certs_merge(roots).build().map_err(failed)?,
            packeta_url,
            packeta_validate_url,
            ppl_url: ppl_url.trim_end_matches('/').to_owned(),
            gls_url,
            inpost_url: inpost_url.trim_end_matches('/').to_owned(),
            dpd_cz_url: dpd_cz_url.trim_end_matches('/').to_owned(),
            balikovna_url: String::new(),
            balikovna_points: None,
            gls_points: None,
            dpd_cz_points: None,
            inpost_points: None,
            secrets,
            ppl_tokens: Arc::default(),
        })
    }

    fn held_points(&self, list: PointList) -> Option<&PickupPoints> {
        match list {
            PointList::Gls => self.gls_points.as_ref(),
            PointList::DpdCz => self.dpd_cz_points.as_ref(),
            PointList::Balikovna => self.balikovna_points.as_ref(),
            PointList::Inpost => None,
        }
    }

    async fn inpost_shop(&self, db: &PgPool, tenant: Uuid) -> Result<Account, Error> {
        let mut tx = tenant_tx(db, tenant).await?;
        let account = account(&mut tx, self, CarrierKind::Inpost).await?;
        tx.commit().await?;
        Ok(account)
    }

    pub async fn search_points(
        &self,
        db: &PgPool,
        tenant: Uuid,
        list: PointList,
        country: &str,
        query: &str,
    ) -> Result<Found, Error> {
        if let (PointList::Inpost, Some(points)) = (list, &self.inpost_points) {
            let account = self.inpost_shop(db, tenant).await?;
            return points.search(tenant, &account.settings, query).await;
        }
        let points = self.held_points(list);
        points
            .ok_or_else(|| Error::Unavailable("no list of pickup points is configured".into()))?
            .search(country, query)
            .await
    }

    pub async fn find_point(
        &self,
        db: &PgPool,
        tenant: Uuid,
        list: PointList,
        point: &PickupPoint,
    ) -> Lookup {
        let id = point.id.trim();
        if let (PointList::Inpost, Some(points)) = (list, &self.inpost_points) {
            return match self.inpost_shop(db, tenant).await {
                Ok(account) => points.find(tenant, &account.settings, id).await,
                Err(_) => Lookup::Unchecked,
            };
        }
        match self.held_points(list) {
            Some(points) => {
                let country = point.country.trim().to_ascii_uppercase();
                points.find(&country, id).await
            }
            None => Lookup::Unchecked,
        }
    }

    pub(crate) async fn refuse_closed(
        &self,
        account: &Account,
        req: &ShipmentRequest,
    ) -> Result<(), Error> {
        let Some(point) = &req.pickup_point else {
            return Ok(());
        };
        let (name, list) = match account.carrier {
            CarrierKind::Packeta | CarrierKind::Ppl => return Ok(()),
            CarrierKind::Inpost => {
                return inpost::refuse_closed(self, &account.settings, req, point).await;
            }
            CarrierKind::Gls => (gls::NAME, PointList::Gls),
            CarrierKind::DpdCz => (dpd_cz::NAME, PointList::DpdCz),
            CarrierKind::Balikovna => (balikovna::NAME, PointList::Balikovna),
        };
        let Some(points) = self.held_points(list) else {
            return Ok(());
        };
        match points.find(&point.country, &point.id).await {
            Lookup::Gone => Err(point_closed(name, point)),
            Lookup::Known(_) | Lookup::Unchecked => Ok(()),
        }
    }

    pub fn with_inpost_points(mut self, url: &str) -> Self {
        self.inpost_points = Some(inpost_points::InpostPoints::new(&self.http, url));
        self
    }

    pub fn with_dpd_cz_points(mut self, url: &str, timing: Timing) -> Self {
        self.dpd_cz_points = Some(PickupPoints::dpd_cz(&self.http, url, timing));
        self
    }

    pub fn with_balikovna(mut self, url: &str) -> Self {
        url.trim_end_matches('/')
            .clone_into(&mut self.balikovna_url);
        self
    }

    pub fn with_balikovna_points(mut self, url: &str, timing: Timing) -> Self {
        self.balikovna_points = Some(PickupPoints::balikovna(&self.http, url, timing));
        self
    }

    pub fn with_gls_points(mut self, url: &str, timing: Timing) -> Self {
        self.gls_points = Some(PickupPoints::new(&self.http, url, timing));
        self
    }

    pub(crate) fn secrets(&self) -> Result<&SecretBox, Error> {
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

#[derive(Debug, Clone)]
pub struct Account {
    pub carrier: CarrierKind,
    settings: Settings,
}

/// The tenant's account for `carrier`. `409 carrier_not_configured` without one.
pub async fn account(
    tx: &mut TenantTx,
    carriers: &Carriers,
    carrier: CarrierKind,
) -> Result<Account, Error> {
    let stored = accounts::stored(tx, carrier.into())
        .await?
        .ok_or_else(|| accounts::not_configured(carrier.into()))?;
    Ok(Account {
        carrier,
        settings: stored.open(tx.tenant_id(), carriers.secrets()?, carrier.into())?,
    })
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub enum ParcelSize {
    A,
    B,
    C,
}

impl ParcelSize {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "A" => Some(Self::A),
            "B" => Some(Self::B),
            "C" => Some(Self::C),
            _ => None,
        }
    }
}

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
    pub pickup_point: Option<PickupPoint>,
    /// Cash on delivery amount (minor units, order currency).
    pub cod_minor: Option<i64>,
    pub value_minor: i64,
    pub currency: String,
    pub weight_g: i64,
    pub parcel_size: Option<ParcelSize>,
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

#[derive(Debug)]
pub(crate) enum Settled {
    Final,
    Parcel(String),
    Refused(Error),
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
    pub(crate) async fn check(
        &self,
        carrier: CarrierKind,
        settings: &Settings,
    ) -> Result<(), Error> {
        match carrier {
            CarrierKind::Packeta => packeta::check(self, settings).await,
            CarrierKind::Ppl => ppl::check(self, settings).await,
            CarrierKind::Gls => gls::check(self, settings).await,
            CarrierKind::Inpost => inpost::check(self, settings).await,
            CarrierKind::DpdCz => dpd_cz::check(self, settings).await,
            CarrierKind::Balikovna => balikovna::check(self, settings).await,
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
            CarrierKind::Inpost => inpost::announce(self, &account.settings, req).await,
            CarrierKind::DpdCz => dpd_cz::announce(self, &account.settings, req).await,
            CarrierKind::Balikovna => balikovna::announce(self, &account.settings, req).await,
        }
    }

    pub(crate) async fn settle(
        &self,
        account: &Account,
        carrier_ref: &str,
        req: &ShipmentRequest,
    ) -> Result<Settled, Error> {
        match account.carrier {
            CarrierKind::Balikovna => {
                balikovna::settle(self, &account.settings, carrier_ref, req).await
            }
            _ => Ok(Settled::Final),
        }
    }

    /// Phase 2: the label (and final references) of an announced shipment; repeatable.
    pub async fn label(
        &self,
        account: &Account,
        announced: &Announced,
        maybe_bought: &mut bool,
    ) -> Result<Label, Error> {
        match account.carrier {
            CarrierKind::Packeta => packeta::label(self, &account.settings, announced).await,
            CarrierKind::Ppl => ppl::label(self, &account.settings, announced).await,
            CarrierKind::Gls => gls::label(self, &account.settings, announced).await,
            CarrierKind::Inpost => {
                inpost::label(self, &account.settings, announced, maybe_bought).await
            }
            CarrierKind::DpdCz => dpd_cz::label(self, &account.settings, announced).await,
            CarrierKind::Balikovna => balikovna::label(self, &account.settings, announced).await,
        }
    }

    pub(crate) async fn take_back_unsold(
        &self,
        account: &Account,
        carrier_ref: &str,
    ) -> Result<TakenBack, Error> {
        match account.carrier {
            CarrierKind::Inpost => {
                inpost::give_up_unsold(self, &account.settings, carrier_ref).await
            }
            _ => {
                let deleted = self.delete(account, carrier_ref).await;
                deleted.map(|()| TakenBack::Yes)
            }
        }
    }

    pub async fn delete(&self, account: &Account, carrier_ref: &str) -> Result<(), Error> {
        match account.carrier {
            CarrierKind::Packeta | CarrierKind::Ppl => Ok(()),
            CarrierKind::Gls => gls::delete(self, &account.settings, carrier_ref).await,
            CarrierKind::Inpost => inpost::delete(self, &account.settings, carrier_ref).await,
            CarrierKind::DpdCz => Err(dpd_cz::delete()),
            CarrierKind::Balikovna => Err(balikovna::delete()),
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
            CarrierKind::Inpost => inpost::track(self, &account.settings, carrier_ref).await,
            CarrierKind::DpdCz => dpd_cz::track(self, &account.settings, carrier_ref).await,
            CarrierKind::Balikovna => balikovna::track(self, &account.settings, carrier_ref).await,
        }
    }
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

fn point_named(point: &PickupPoint) -> String {
    let which = format!("{}, {}, {}", point.name, point.street, point.city);
    which.chars().take(150).collect()
}

fn point_closed(name: &str, point: &PickupPoint) -> Error {
    Error::Field {
        code: "pickup_point_closed",
        detail: format!("{name}: this pickup point no longer takes parcels"),
        field: point_named(point),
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
            let carrier = CarrierKind::ALL
                .into_iter()
                .find(|c| c.as_str() == key)
                .unwrap_or_else(|| panic!("{key}: not in ALL"));
            let module = carrier.module();
            assert!(
                module.fields.contains(&SENDER_LABEL)
                    || matches!(
                        carrier,
                        CarrierKind::Inpost | CarrierKind::DpdCz | CarrierKind::Balikovna
                    ),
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
            "http://inpost".into(),
            "http://dpd".into(),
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
