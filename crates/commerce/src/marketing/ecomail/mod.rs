//! Newsletter contacts in step with one list at Ecomail.
//!
//! - **Settings** ([`state`], [`update`], [`check`], [`remove`]): the merchant's API key (sealed,
//!   never returned), the list and a switch.
//! - **Exchange** ([`exchange::sync`], every minute): an address whose state in the shop is not the
//!   one settled with Ecomail is read there, then written to one side. The settled state is unknown
//!   from before the read until the answer to the write, so a run can stop anywhere and be repeated.
//!   Only confirmed, consented subscribers are sent. "Subscribed" at Ecomail changes nothing here.
//! - **Leaving**: the later of the confirmation in the shop and the unsubscription at Ecomail
//!   decides; without a date, leaving does. A hard bounce or complaint there blocks our newsletters.
//! - **Hints** ([`hint`]): Ecomail's status message is unsigned, so it only marks an address to be
//!   read. What was missed is found by the hourly read of everybody who left ([`exchange`]).
//! - **Another key or list** ([`update`]): starts over, after a last read of who left the old list.
//! - **Erasure** ([`forget`]): a deletion keeps the key of its account and runs only there. One that
//!   can no longer run waits for the merchant ([`deleted_by_hand`]).

mod client;
pub mod exchange;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{audit, capability};
use client::No;
pub use client::{Ecomail, EcomailList};

const SHOWN: i64 = 20;

#[derive(Serialize, Deserialize)]
struct Credentials {
    key: String,
    callback: String,
}

fn aad(tenant: Uuid) -> Vec<u8> {
    format!("ecomail:{tenant}").into_bytes()
}

impl Credentials {
    fn open(ecomail: &Ecomail, tenant: Uuid, sealed: &[u8]) -> Result<Self, Error> {
        let plain = ecomail.secrets.open(sealed, &aad(tenant));
        let plain = plain.map_err(|e| Error::Internal(e.to_string()))?;
        serde_json::from_slice(&plain)
            .map_err(|_| Error::Internal("stored Ecomail credentials are malformed".into()))
    }

    fn seal(&self, ecomail: &Ecomail, tenant: Uuid) -> Result<Vec<u8>, Error> {
        let plain = serde_json::to_vec(self).map_err(|e| Error::Internal(e.to_string()))?;
        Ok(ecomail.secrets.seal(&plain, &aad(tenant)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EcomailProblem {
    KeyRefused,
    ListGone,
    Unreachable,
    /// Too many calls: Ecomail said how long to wait (`wait_until`).
    AskedToWait,
}

impl EcomailProblem {
    fn as_str(self) -> &'static str {
        match self {
            Self::KeyRefused => "key_refused",
            Self::ListGone => "list_gone",
            Self::Unreachable => "unreachable",
            Self::AskedToWait => "asked_to_wait",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        [
            Self::KeyRefused,
            Self::ListGone,
            Self::Unreachable,
            Self::AskedToWait,
        ]
        .into_iter()
        .find(|p| p.as_str() == s)
    }
}

/// An address Ecomail does not take. It is tried again once a day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EcomailRefusal {
    pub email: String,
    pub at: DateTime<Utc>,
}

/// An erased person the shop can no longer delete at Ecomail: somebody has to do it there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EcomailByHand {
    pub id: Uuid,
    pub email: String,
    /// The last characters of the key of the account that has the contact.
    pub key_hint: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct EcomailState {
    pub connected: bool,
    /// The last characters of the stored key, to tell keys apart.
    pub key_hint: Option<String>,
    pub list: Option<EcomailList>,
    pub enabled: bool,
    /// The address for the list's webhook at Ecomail. It holds a secret: only for administrators.
    pub callback_url: Option<String>,
    /// When Ecomail last answered an exchange.
    pub worked_at: Option<DateTime<Utc>>,
    /// Why the last exchange stopped; absent once one went through.
    pub problem: Option<EcomailProblem>,
    pub problem_at: Option<DateTime<Utc>>,
    pub wait_until: Option<DateTime<Utc>>,
    /// Subscribers the list has from the shop.
    pub sent: i64,
    /// Changes in the shop that Ecomail does not have yet.
    pub waiting: i64,
    /// Erased people Ecomail has not deleted yet.
    pub erasures_waiting: i64,
    /// Up to 20 erased people to delete at Ecomail by hand, the oldest first.
    pub by_hand: Vec<EcomailByHand>,
    pub by_hand_total: i64,
    /// Up to 20 addresses Ecomail refused, the newest first.
    pub refused: Vec<EcomailRefusal>,
    pub refused_total: i64,
}

/// Absent fields keep their value.
#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EcomailUpdate {
    /// Stored encrypted, never returned.
    pub key: Option<String>,
    pub list_id: Option<i64>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EcomailCheckResult {
    Passed,
    Refused,
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EcomailCheck {
    pub result: EcomailCheckResult,
    /// The lists of the account, to choose from.
    pub lists: Vec<EcomailList>,
}

fn not_connected() -> Error {
    Error::Conflict {
        code: "ecomail_not_connected",
        detail: "enter the Ecomail API key first".into(),
    }
}

async fn stored_key(tx: &mut TenantTx, ecomail: &Ecomail) -> Result<Option<String>, Error> {
    let sealed = sqlx::query_scalar!("SELECT credentials FROM ecomail_accounts")
        .fetch_optional(&mut **tx)
        .await?;
    let tenant = tx.tenant_id();
    let opened = sealed.map(|s| Credentials::open(ecomail, tenant, &s));
    Ok(opened.transpose()?.map(|c| c.key))
}

pub async fn state(
    tx: &mut TenantTx,
    ecomail: Option<&Ecomail>,
    for_admin: bool,
) -> Result<EcomailState, Error> {
    let erasures = sqlx::query!(
        r#"SELECT count(credentials) AS "waiting!",
                  count(*) FILTER (WHERE credentials IS NULL) AS "by_hand!"
           FROM ecomail_erasures"#
    )
    .fetch_one(&mut **tx)
    .await?;
    let by_hand = sqlx::query_as!(
        EcomailByHand,
        "SELECT id, email, key_hint FROM ecomail_erasures
         WHERE credentials IS NULL ORDER BY id LIMIT $1",
        SHOWN
    )
    .fetch_all(&mut **tx)
    .await?;
    let Some(a) = sqlx::query!(
        "SELECT credentials, key_hint, list_id, list_name, enabled, wait_until, worked_at, problem,
                problem_at
         FROM ecomail_accounts"
    )
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(EcomailState {
            by_hand,
            by_hand_total: erasures.by_hand,
            ..EcomailState::default()
        });
    };
    let tenant = tx.tenant_id();
    let callback_url = ecomail.filter(|_| for_admin).and_then(|e| {
        let opened = Credentials::open(e, tenant, &a.credentials);
        let opened = opened.inspect_err(|e| tracing::warn!(error = %e, "Ecomail not opened"));
        e.callback_url(tenant, &opened.ok()?.callback)
    });
    let counts = sqlx::query!(
        r#"SELECT count(*) FILTER (WHERE settled = 'in') AS "sent!",
                  count(*) FILTER (WHERE refused IS NOT NULL) AS "refused!"
           FROM ecomail_contacts"#
    )
    .fetch_one(&mut **tx)
    .await?;
    let refused = sqlx::query_as!(
        EcomailRefusal,
        r#"SELECT email, refused_at AS "at!" FROM ecomail_contacts
           WHERE refused IS NOT NULL AND refused_at IS NOT NULL
           ORDER BY refused_at DESC, email LIMIT $1"#,
        SHOWN
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(EcomailState {
        connected: true,
        key_hint: Some(a.key_hint),
        list: a
            .list_id
            .zip(a.list_name)
            .map(|(id, name)| EcomailList { id, name }),
        enabled: a.enabled,
        callback_url,
        worked_at: a.worked_at,
        problem: a.problem.as_deref().and_then(EcomailProblem::parse),
        problem_at: a.problem_at,
        wait_until: a.wait_until.filter(|at| *at > Utc::now()),
        sent: counts.sent,
        waiting: exchange::waiting(tx).await?,
        erasures_waiting: erasures.waiting,
        by_hand,
        by_hand_total: erasures.by_hand,
        refused,
        refused_total: counts.refused,
    })
}

fn checked_key(raw: &str) -> Result<&str, Error> {
    let key = raw.trim();
    if (8..=200).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic()) {
        return Ok(key);
    }
    let detail = "8-200 characters without spaces or accented letters".into();
    let code = "invalid_ecomail_key";
    Err(Error::Validation { code, detail }.in_field("key"))
}

pub async fn update(
    db: &PgPool,
    ecomail: &Ecomail,
    tenant: Uuid,
    actor: &str,
    input: &EcomailUpdate,
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let used = stored_key(&mut tx, ecomail).await?;
    tx.commit().await?;
    let key = match &input.key {
        Some(raw) => checked_key(raw)?.to_owned(),
        None => used.clone().ok_or_else(not_connected)?,
    };
    let new_key = used.as_ref() != Some(&key);
    let lists = if new_key || input.key.is_some() || input.list_id.is_some() {
        let lists = ecomail.lists(&key).await.map_err(|no| match no {
            No::KeyRefused => Error::Validation {
                code: "ecomail_key_refused",
                detail: "Ecomail does not accept this API key".into(),
            }
            .in_field("key"),
            _ => Error::Unavailable("Ecomail does not answer".into()),
        })?;
        Some(lists)
    } else {
        None
    };
    let chosen = match input.list_id {
        Some(id) => {
            let found = lists.iter().flatten().find(|l| l.id == id);
            Some(found.cloned().ok_or_else(|| {
                Error::Validation {
                    code: "unknown_ecomail_list",
                    detail: "the Ecomail account has no such list".into(),
                }
                .in_field("list_id")
            })?)
        }
        None => None,
    };

    let mut tx = tenant_tx(db, tenant).await?;
    let before = sqlx::query!(
        "SELECT credentials, list_id, list_name, enabled FROM ecomail_accounts FOR UPDATE"
    )
    .fetch_optional(&mut *tx)
    .await?;
    let opened = before
        .as_ref()
        .map(|b| Credentials::open(ecomail, tenant, &b.credentials))
        .transpose()?;
    if opened.as_ref().map(|c| &c.key) != used.as_ref() {
        return Err(Error::Conflict {
            code: "ecomail_changed",
            detail: "the connection was changed meanwhile; nothing was saved".into(),
        });
    }
    let old = before
        .as_ref()
        .and_then(|b| b.list_id.zip(b.list_name.clone()))
        .map(|(id, name)| EcomailList { id, name });
    let kept = old
        .clone()
        .filter(|l| !new_key || lists.iter().flatten().any(|other| other == l));
    let list = chosen.or(kept);
    let was_on = before.as_ref().is_some_and(|b| b.enabled);
    let enabled = match input.enabled {
        Some(true) if list.is_none() => {
            return Err(Error::Conflict {
                code: "ecomail_list_not_chosen",
                detail: "choose a list first".into(),
            });
        }
        Some(on) => on,
        None => was_on && list.is_some(),
    };
    let credentials = Credentials {
        callback: opened.map_or_else(|| capability::mint().token, |c| c.callback),
        key,
    };
    let hint = credentials.key[credentials.key.len() - 4..].to_owned();
    let restart = new_key || old.as_ref().map(|l| l.id) != list.as_ref().map(|l| l.id);
    if restart {
        sqlx::query!(
            "INSERT INTO ecomail_old_lists (tenant_id, credentials, list_id)
             SELECT tenant_id, credentials, list_id FROM ecomail_accounts
             WHERE list_id IS NOT NULL AND EXISTS (SELECT 1 FROM ecomail_contacts)"
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!("DELETE FROM ecomail_contacts")
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query!(
        "INSERT INTO ecomail_accounts (tenant_id, credentials, key_hint, callback_hash, list_id,
             list_name, enabled)
         VALUES ($1, $2, $3, $4, $5, left($6, 200), $7)
         ON CONFLICT (tenant_id) DO UPDATE SET credentials = EXCLUDED.credentials,
             key_hint = EXCLUDED.key_hint, list_id = EXCLUDED.list_id,
             list_name = EXCLUDED.list_name, enabled = EXCLUDED.enabled, updated_at = now()",
        tenant,
        credentials.seal(ecomail, tenant)?,
        hint,
        capability::hash(&credentials.callback),
        list.as_ref().map(|l| l.id),
        list.as_ref().map(|l| l.name.as_str()),
        enabled
    )
    .execute(&mut *tx)
    .await?;
    if restart {
        sqlx::query!(
            "UPDATE ecomail_accounts SET epoch = platform.uuid_v7(), busy_until = NULL,
                 worked_at = NULL"
        )
        .execute(&mut *tx)
        .await?;
    }
    if restart || (enabled && !was_on) {
        sqlx::query!(
            "UPDATE ecomail_accounts SET read_status = NULL, read_page = 1, read_at = NULL,
                 wait_until = NULL, problem = NULL, problem_at = NULL"
        )
        .execute(&mut *tx)
        .await?;
    }
    audit::record(
        &mut tx,
        actor,
        "ecomail.updated",
        "ecomail",
        None,
        &json!({
            "new_key": new_key,
            "list": list.as_ref().map(|l| l.name.as_str()),
            "enabled": enabled,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn check(db: &PgPool, ecomail: &Ecomail, tenant: Uuid) -> Result<EcomailCheck, Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let key = stored_key(&mut tx, ecomail).await?;
    tx.commit().await?;
    let key = key.ok_or_else(not_connected)?;
    let (result, lists) = match ecomail.lists(&key).await {
        Ok(lists) => (EcomailCheckResult::Passed, lists),
        Err(No::KeyRefused) => (EcomailCheckResult::Refused, Vec::new()),
        Err(_) => (EcomailCheckResult::Unreachable, Vec::new()),
    };
    if result == EcomailCheckResult::Passed {
        let mut tx = tenant_tx(db, tenant).await?;
        sqlx::query!(
            "UPDATE ecomail_accounts SET wait_until = NULL
             WHERE problem IS DISTINCT FROM 'asked_to_wait'"
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
    }
    Ok(EcomailCheck { result, lists })
}

pub async fn remove(tx: &mut TenantTx, actor: &str) -> Result<(), Error> {
    let removed = sqlx::query!("DELETE FROM ecomail_accounts")
        .execute(&mut **tx)
        .await?;
    if removed.rows_affected() == 0 {
        return Ok(());
    }
    sqlx::query!("UPDATE ecomail_erasures SET credentials = NULL")
        .execute(&mut **tx)
        .await?;
    audit::record(tx, actor, "ecomail.removed", "ecomail", None, &json!({})).await?;
    Ok(())
}

/// Ecomail does not sign its message about a contact, so it is only a reason to ask Ecomail.
pub async fn hint(db: &PgPool, tenant: Uuid, secret: &str, message: &[u8]) -> Result<(), Error> {
    let message: Value = serde_json::from_slice(message).unwrap_or_default();
    let email = message.pointer("/payload/email").and_then(Value::as_str);
    let email = email.and_then(|e| crate::staff::normalize_email(e).ok());
    let Some(email) = email.filter(|_| capability::well_formed(secret)) else {
        return Ok(());
    };
    let mut tx = tenant_tx(db, tenant).await?;
    sqlx::query!(
        "INSERT INTO ecomail_contacts (tenant_id, email, look_at)
         SELECT s.tenant_id, s.email, now() FROM subscribers s
         WHERE s.email = $1 AND s.status = 'subscribed'
           AND EXISTS (SELECT 1 FROM ecomail_accounts a WHERE a.callback_hash = $2 AND a.enabled)
         ON CONFLICT (tenant_id, email) DO UPDATE SET look_at = now()",
        email,
        capability::hash(secret)
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn forget(tx: &mut TenantTx, emails: &[String]) -> Result<(), Error> {
    sqlx::query!("DELETE FROM ecomail_contacts WHERE email = ANY($1)", emails)
        .execute(&mut **tx)
        .await?;
    sqlx::query!(
        "INSERT INTO ecomail_erasures (tenant_id, email, credentials, key_hint)
         SELECT a.tenant_id, e.email, a.credentials, a.key_hint
         FROM ecomail_accounts a, (SELECT DISTINCT unnest($1::text[]) AS email) e
         ON CONFLICT (tenant_id, email, credentials) DO NOTHING",
        emails
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The merchant says that a person of [`EcomailState::by_hand`] is deleted at Ecomail.
pub async fn deleted_by_hand(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<(), Error> {
    let done = sqlx::query!(
        "DELETE FROM ecomail_erasures WHERE id = $1 AND credentials IS NULL",
        id
    )
    .execute(&mut **tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Error::NotFound);
    }
    audit::record(
        tx,
        actor,
        "ecomail.deleted_by_hand",
        "ecomail",
        None,
        &json!({}),
    )
    .await?;
    Ok(())
}
