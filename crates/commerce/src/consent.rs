//! Consent (spec A20, §7.3, §14). `consent_records` is append-only evidence: every choice is
//! a new row, and the latest row per (subject, purpose) is the current state. Anything that
//! depends on consent (forwarding events, sending marketing, personalization) asks
//! [`current`] at execution time; purposes claimed by a client (e.g. in a beacon) are never
//! trusted.
//!
//! Subjects: `anon` (a random id in the first-party consent cookie, set only after a choice),
//! `customer` (email purposes chosen on the account origin or at checkout placement) and
//! `email` (consents given with an address but without an account).

use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::markets::invalid;

/// Version of the platform's consent texts (banner, preferences page). Change it when the
/// wording changes: stored records keep the version the person agreed to.
pub const TEXT_VERSION: &str = "2026-10-16";

pub const FIRST_EXPERIMENTS_TEXT_VERSION: &str = "2026-10-16";

pub fn covers_experiments(text_version: &str) -> bool {
    let date = |v| chrono::NaiveDate::parse_from_str(v, "%Y-%m-%d").ok();
    date(text_version).is_some_and(|d| date(FIRST_EXPERIMENTS_TEXT_VERSION).is_some_and(|c| d >= c))
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ConsentPurpose {
    Analytics,
    Ads,
    Personalization,
    EmailMarketing,
    ReviewInvites,
}

impl ConsentPurpose {
    pub const ALL: [Self; 5] = [
        Self::Analytics,
        Self::Ads,
        Self::Personalization,
        Self::EmailMarketing,
        Self::ReviewInvites,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Analytics => "analytics",
            Self::Ads => "ads",
            Self::Personalization => "personalization",
            Self::EmailMarketing => "email_marketing",
            Self::ReviewInvites => "review_invites",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    /// 32 lowercase hex characters (128 random bits).
    Anon(String),
    Customer(Uuid),
    /// A normalized address.
    Email(String),
}

impl Subject {
    fn parts(&self) -> (&'static str, String) {
        match self {
            Self::Anon(id) => ("anon", id.clone()),
            Self::Customer(id) => ("customer", id.to_string()),
            Self::Email(e) => ("email", e.clone()),
        }
    }
}

/// A new anonymous subject id.
pub fn new_anon_id() -> String {
    hex::encode(rand::random::<[u8; 16]>())
}

/// Shape check for an anonymous subject id from a cookie.
pub fn well_formed_anon(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Per-purpose choices: `None` = not asked (or not part of this choice).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Purposes {
    #[serde(default)]
    pub analytics: Option<bool>,
    #[serde(default)]
    pub ads: Option<bool>,
    #[serde(default)]
    pub personalization: Option<bool>,
    #[serde(default)]
    pub email_marketing: Option<bool>,
    #[serde(default)]
    pub review_invites: Option<bool>,
}

impl Purposes {
    pub fn get(&self, p: ConsentPurpose) -> Option<bool> {
        match p {
            ConsentPurpose::Analytics => self.analytics,
            ConsentPurpose::Ads => self.ads,
            ConsentPurpose::Personalization => self.personalization,
            ConsentPurpose::EmailMarketing => self.email_marketing,
            ConsentPurpose::ReviewInvites => self.review_invites,
        }
    }

    fn set(&mut self, p: ConsentPurpose, v: Option<bool>) {
        let slot = match p {
            ConsentPurpose::Analytics => &mut self.analytics,
            ConsentPurpose::Ads => &mut self.ads,
            ConsentPurpose::Personalization => &mut self.personalization,
            ConsentPurpose::EmailMarketing => &mut self.email_marketing,
            ConsentPurpose::ReviewInvites => &mut self.review_invites,
        };
        *slot = v;
    }

    fn choices(&self) -> Vec<(ConsentPurpose, bool)> {
        ConsentPurpose::ALL
            .into_iter()
            .filter_map(|p| self.get(p).map(|g| (p, g)))
            .collect()
    }
}

/// The browser's cookie categories: all `/_p/consent` may set (C9).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CookiePurposes {
    #[serde(default)]
    pub analytics: Option<bool>,
    #[serde(default)]
    pub ads: Option<bool>,
    #[serde(default)]
    pub personalization: Option<bool>,
}

/// A choice as posted to `/_p/consent` (the contract in `docs/decisions/consent-contract.md`).
/// Other keys, `source` included, are ignored: the server records where the choice came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CookieChoice {
    pub purposes: CookiePurposes,
    /// The consent text version the person saw (`GET /shop` → `consent.text_version`).
    pub text_version: String,
}

/// Where a choice was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The theme's consent banner, as claimed by clients before C9.
    #[default]
    Banner,
    /// The preferences page, as claimed by clients before C9.
    Preferences,
    /// Checkout checkboxes (WP10).
    Checkout,
    /// Copied from the anonymous subject at sign-in before SHOP-95; never accepted.
    Linked,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Banner => "banner",
            Self::Preferences => "preferences",
            Self::Checkout => "checkout",
            Self::Linked => "linked",
        }
    }
}

/// A choice on the account origin (`/_p/account/consent`) or at checkout placement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ConsentChoice {
    pub purposes: Purposes,
    /// The consent text version the person saw (`GET /shop` → `consent.text_version`).
    pub text_version: String,
    /// Ignored on the account origin (recorded as `account`).
    #[serde(default)]
    pub source: Source,
}

/// Current consent of a subject.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ConsentState {
    pub purposes: Purposes,
    /// Text version of the latest choice; `None` = no choice yet (show the banner).
    pub text_version: Option<String>,
}

pub fn valid_text_version(v: &str) -> bool {
    (1..=32).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Records a choice (only the purposes present in it). Clients may not claim `linked`.
pub async fn record(
    tx: &mut TenantTx,
    subject: &Subject,
    choice: &ConsentChoice,
    ip_hash: Option<&[u8]>,
) -> Result<(), Error> {
    if !valid_text_version(&choice.text_version) {
        return Err(invalid(
            "invalid_text_version",
            "text_version must be 1-32 of [A-Za-z0-9_-]",
        ));
    }
    if choice.source == Source::Linked {
        return Err(invalid(
            "invalid_source",
            "source must be banner or preferences",
        ));
    }
    let choices = choice.purposes.choices();
    if choices.is_empty() {
        return Err(invalid("no_purposes", "choose at least one purpose"));
    }
    insert(
        tx,
        subject,
        &choices,
        &choice.text_version,
        choice.source.as_str(),
        ip_hash,
    )
    .await
}

pub async fn record_anonymous(
    tx: &mut TenantTx,
    anon: &str,
    choice: &CookieChoice,
    ip_hash: Option<&[u8]>,
) -> Result<(), Error> {
    if !valid_text_version(&choice.text_version) {
        return Err(invalid(
            "invalid_text_version",
            "text_version must be 1-32 of [A-Za-z0-9_-]",
        ));
    }
    let c = choice.purposes;
    let choices = Purposes {
        analytics: c.analytics,
        ads: c.ads,
        personalization: c.personalization,
        ..Purposes::default()
    }
    .choices();
    if choices.is_empty() {
        return Err(invalid("no_purposes", "choose at least one purpose"));
    }
    insert(
        tx,
        &Subject::Anon(anon.to_owned()),
        &choices,
        &choice.text_version,
        "browser",
        ip_hash,
    )
    .await
}

pub async fn cookie_state(tx: &mut TenantTx, anon: &str) -> Result<ConsentState, Error> {
    let all = state(tx, &Subject::Anon(anon.to_owned())).await?;
    Ok(ConsentState {
        purposes: Purposes {
            email_marketing: None,
            review_invites: None,
            ..all.purposes
        },
        text_version: all.text_version,
    })
}

/// A signed-in customer's email preferences, saved on the account origin (source `account`).
/// Cookie purposes belong to the browser, not the account, and are refused.
pub async fn record_account(
    tx: &mut TenantTx,
    customer_id: Uuid,
    choice: &ConsentChoice,
    ip_hash: Option<&[u8]>,
) -> Result<(), Error> {
    let p = choice.purposes;
    if p.analytics.is_some() || p.ads.is_some() || p.personalization.is_some() {
        return Err(invalid(
            "cookie_purpose",
            "only email_marketing and review_invites are saved on the account",
        ));
    }
    if !valid_text_version(&choice.text_version) {
        return Err(invalid(
            "invalid_text_version",
            "text_version must be 1-32 of [A-Za-z0-9_-]",
        ));
    }
    let choices = p.choices();
    if choices.is_empty() {
        return Err(invalid("no_purposes", "choose at least one purpose"));
    }
    insert(
        tx,
        &Subject::Customer(customer_id),
        &choices,
        &choice.text_version,
        "account",
        ip_hash,
    )
    .await
}

/// The email purposes of a customer (the account origin's preferences page).
pub async fn account_state(tx: &mut TenantTx, customer_id: Uuid) -> Result<ConsentState, Error> {
    let all = state(tx, &Subject::Customer(customer_id)).await?;
    Ok(ConsentState {
        purposes: Purposes {
            email_marketing: all.purposes.email_marketing,
            review_invites: all.purposes.review_invites,
            ..Purposes::default()
        },
        text_version: all.text_version,
    })
}

/// Records a choice made through a platform flow rather than a consent form: the newsletter
/// double opt-in (`double_opt_in`), an unsubscribe link (`unsubscribe`), staff acting on a
/// request (`admin`) or a spam complaint (`complaint`). `source` is `^[a-z_]{1,32}$`.
pub async fn record_server(
    tx: &mut TenantTx,
    subject: &Subject,
    purpose: ConsentPurpose,
    granted: bool,
    text_version: &str,
    source: &'static str,
    ip_hash: Option<&[u8]>,
) -> Result<(), Error> {
    insert(
        tx,
        subject,
        &[(purpose, granted)],
        text_version,
        source,
        ip_hash,
    )
    .await
}

/// Records a grant given elsewhere (a subscriber import, source `import`) at the time it was
/// given, so any later decision of the subject still wins. Recording the same grant again is
/// a no-op. Grants only: nothing is withdrawn or cancelled here.
pub async fn record_imported_grant(
    tx: &mut TenantTx,
    subject: &Subject,
    purpose: ConsentPurpose,
    text_version: &str,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<(), Error> {
    if !valid_text_version(text_version) {
        return Err(invalid(
            "invalid_text_version",
            "text_version must be 1-32 of [A-Za-z0-9_-]",
        ));
    }
    let (kind, id) = subject.parts();
    sqlx::query!(
        "INSERT INTO consent_records (tenant_id, subject_type, subject_id, purpose, granted,
                                      text_version, source, at)
         SELECT $1, $2, $3, $4, true, $5, 'import', $6
         WHERE NOT EXISTS (SELECT 1 FROM consent_records
                           WHERE subject_type = $2 AND subject_id = $3 AND purpose = $4
                             AND source = 'import' AND at = $6)",
        tx.tenant_id(),
        kind,
        id,
        purpose.as_str(),
        text_version,
        at
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn record_imported_refusal(
    tx: &mut TenantTx,
    subject: &Subject,
    purpose: ConsentPurpose,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<(), Error> {
    let (kind, id) = subject.parts();
    let recorded = sqlx::query!(
        "INSERT INTO consent_records (tenant_id, subject_type, subject_id, purpose, granted,
                                      text_version, source, at)
         SELECT $1, $2, $3, $4, false, $5, 'import', $6
         WHERE NOT EXISTS (SELECT 1 FROM consent_records c
                           WHERE c.subject_type = $2 AND c.subject_id = $3 AND c.purpose = $4
                             AND ((c.source <> 'import' AND c.at > $6)
                                  OR (c.source = 'import' AND NOT c.granted AND c.at = $6)))
           AND NOT EXISTS (SELECT 1 FROM consent_records c
                           WHERE c.subject_type = 'customer' AND c.purpose = $4
                             AND c.source <> 'import' AND c.at > $6
                             AND c.subject_id IN (SELECT id::text FROM customers WHERE email = $3
                                                  UNION SELECT customer_id::text FROM subscribers
                                                        WHERE email = $3))",
        tx.tenant_id(),
        kind,
        id,
        purpose.as_str(),
        crate::portability::import_subscribers::IMPORTED_TEXT_VERSION,
        at
    )
    .execute(&mut **tx)
    .await?
    .rows_affected()
        > 0;
    if recorded && purpose == ConsentPurpose::EmailMarketing {
        crate::marketing::subscribers::on_withdrawal(tx, subject).await?;
    }
    Ok(())
}

async fn insert(
    tx: &mut TenantTx,
    subject: &Subject,
    choices: &[(ConsentPurpose, bool)],
    text_version: &str,
    source: &str,
    ip_hash: Option<&[u8]>,
) -> Result<(), Error> {
    if let Subject::Anon(anon) = subject {
        lock_anon(tx, anon).await?;
    }
    let (kind, id) = subject.parts();
    let purposes: Vec<&str> = choices.iter().map(|(p, _)| p.as_str()).collect();
    let granted: Vec<bool> = choices.iter().map(|(_, g)| *g).collect();
    sqlx::query!(
        "INSERT INTO consent_records (tenant_id, subject_type, subject_id, purpose, granted,
                                      text_version, source, ip_hash)
         SELECT $1, $2, $3, p, g, $6, $7, $8 FROM unnest($4::text[], $5::bool[]) AS c(p, g)",
        tx.tenant_id(),
        kind,
        id,
        &purposes as &[&str],
        &granted,
        text_version,
        source,
        ip_hash
    )
    .execute(&mut **tx)
    .await?;
    // A20: a withdrawal stops what is still queued for the subject.
    if choices.contains(&(ConsentPurpose::Ads, false)) {
        crate::adtracking::cancel_for_subject(tx, subject).await?;
    }
    if choices.contains(&(ConsentPurpose::EmailMarketing, false)) {
        crate::marketing::subscribers::on_withdrawal(tx, subject).await?;
    }
    Ok(())
}

pub(crate) async fn lock_anon(tx: &mut TenantTx, anon: &str) -> Result<(), Error> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
        format!("consent:{}:anon:{anon}", tx.tenant_id())
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The subject's current state: the latest record per purpose.
pub async fn state(tx: &mut TenantTx, subject: &Subject) -> Result<ConsentState, Error> {
    let (kind, id) = subject.parts();
    let rows = sqlx::query!(
        "SELECT DISTINCT ON (purpose) purpose, granted, text_version, at
         FROM consent_records WHERE subject_type = $1 AND subject_id = $2
         ORDER BY purpose, at DESC, id DESC",
        kind,
        id
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut purposes = Purposes::default();
    let mut latest: Option<(chrono::DateTime<chrono::Utc>, String)> = None;
    for r in rows {
        if let Some(p) = ConsentPurpose::ALL
            .into_iter()
            .find(|p| p.as_str() == r.purpose)
        {
            purposes.set(p, Some(r.granted));
        }
        if latest.as_ref().is_none_or(|(at, _)| r.at > *at) {
            latest = Some((r.at, r.text_version));
        }
    }
    Ok(ConsentState {
        purposes,
        text_version: latest.map(|(_, v)| v),
    })
}

/// Whether `subject` currently grants `purpose` (A20). No record means no consent.
pub async fn current(
    tx: &mut TenantTx,
    subject: &Subject,
    purpose: ConsentPurpose,
) -> Result<bool, Error> {
    Ok(latest(tx, subject, purpose).await?.unwrap_or(false))
}

/// The subject's latest choice for `purpose`; `None` when never asked.
pub async fn latest(
    tx: &mut TenantTx,
    subject: &Subject,
    purpose: ConsentPurpose,
) -> Result<Option<bool>, Error> {
    Ok(latest_record(tx, subject, purpose)
        .await?
        .map(|r| r.granted))
}

pub async fn analytics_covers_experiments(
    tx: &mut TenantTx,
    subject: &Subject,
) -> Result<bool, Error> {
    Ok(latest_record(tx, subject, ConsentPurpose::Analytics)
        .await?
        .is_some_and(|r| r.granted && covers_experiments(&r.text_version)))
}

struct LatestChoice {
    granted: bool,
    text_version: String,
}

async fn latest_record(
    tx: &mut TenantTx,
    subject: &Subject,
    purpose: ConsentPurpose,
) -> Result<Option<LatestChoice>, Error> {
    let (kind, id) = subject.parts();
    Ok(sqlx::query_as!(
        LatestChoice,
        "SELECT granted, text_version FROM consent_records
         WHERE subject_type = $1 AND subject_id = $2 AND purpose = $3
         ORDER BY at DESC, id DESC LIMIT 1",
        kind,
        id,
        purpose.as_str()
    )
    .fetch_optional(&mut **tx)
    .await?)
}

/// The latest choice for `purpose` over several subjects of one person (a newsletter address
/// and the customer account with that address): the most recent decision wins. `None` when
/// none of them was ever asked.
pub async fn latest_any(
    tx: &mut TenantTx,
    subjects: &[Subject],
    purpose: ConsentPurpose,
) -> Result<Option<bool>, Error> {
    let (kinds, ids): (Vec<&str>, Vec<String>) = subjects.iter().map(Subject::parts).unzip();
    Ok(sqlx::query_scalar!(
        "SELECT c.granted FROM consent_records c
         JOIN unnest($1::text[], $2::text[]) AS s(kind, id)
           ON c.subject_type = s.kind AND c.subject_id = s.id
         WHERE c.purpose = $3
         ORDER BY c.at DESC, c.id DESC LIMIT 1",
        &kinds as &[&str],
        &ids,
        purpose.as_str()
    )
    .fetch_optional(&mut **tx)
    .await?)
}

/// The script-readable summary the edge stores in the `consent` cookie, in the SDK's format
/// (`@platform/storefront-sdk/consent`): the granted purposes, comma-separated, in
/// [`ConsentPurpose::ALL`] order (empty = decided, nothing granted). `None` before any choice.
/// A UI hint for themes only; the server resolves consent from the records.
pub fn summary(state: &ConsentState) -> Option<String> {
    state.text_version.as_ref()?;
    Some(
        ConsentPurpose::ALL
            .into_iter()
            .filter(|p| state.purposes.get(*p) == Some(true))
            .map(ConsentPurpose::as_str)
            .collect::<Vec<_>>()
            .join(","),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anon_ids_are_128_bit_hex() {
        let a = new_anon_id();
        assert!(well_formed_anon(&a));
        assert_ne!(a, new_anon_id());
        assert!(!well_formed_anon(&a.to_uppercase()));
        assert!(!well_formed_anon("short"));
    }

    #[test]
    fn choice_json_is_strict() {
        let ok: ConsentChoice = serde_json::from_str(
            r#"{"purposes":{"analytics":true,"ads":false},"text_version":"2026-09-25"}"#,
        )
        .unwrap();
        assert_eq!(ok.purposes.analytics, Some(true));
        assert_eq!(ok.purposes.personalization, None);
        assert_eq!(ok.source, Source::Banner);
        assert!(
            serde_json::from_str::<ConsentChoice>(
                r#"{"purposes":{"tracking":true},"text_version":"v1"}"#
            )
            .is_err()
        );
        assert!(valid_text_version("2026-09-25"));
        assert!(!valid_text_version("v1;drop"));
        assert!(!valid_text_version(""));
    }

    #[test]
    fn only_dated_versions_from_the_experiments_text_cover_experiments() {
        assert!(covers_experiments("2026-10-16"));
        assert!(covers_experiments("2026-11-01"));
        assert!(covers_experiments("2027-01-05"));
        assert!(covers_experiments(TEXT_VERSION));
        for v in [
            "2026-09-25",
            "2026-10-15",
            "1",
            "imported",
            "2026-10-16x",
            "2026-1-160",
            "2026_10_16",
            "9999-99-99a",
            "",
        ] {
            assert!(!covers_experiments(v), "{v}");
        }
    }

    #[test]
    fn summary_encodes_the_state_for_the_banner() {
        let mut s = ConsentState {
            purposes: Purposes {
                analytics: Some(true),
                ads: Some(false),
                ..Purposes::default()
            },
            text_version: Some("2026-09-25".into()),
        };
        assert_eq!(summary(&s).as_deref(), Some("analytics"));
        s.purposes.personalization = Some(true);
        assert_eq!(summary(&s).as_deref(), Some("analytics,personalization"));
        s.purposes = Purposes {
            ads: Some(false),
            ..Purposes::default()
        };
        assert_eq!(summary(&s).as_deref(), Some(""), "decided, nothing granted");
        s.text_version = None;
        assert_eq!(summary(&s), None);
    }
}
