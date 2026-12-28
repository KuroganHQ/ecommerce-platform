//! Newsletter contacts in step with one list at Ecomail.
//!
//! - **Connection** ([`update`], [`check`], [`end`]): one API key (sealed, never returned) and one
//!   list; neither changes. For another key or list the merchant ends it and starts a new one,
//!   which takes nothing over.
//! - **Exchange** ([`exchange::sync`], every minute): an address whose state in the shop is not the
//!   one settled with Ecomail is read there, then written to one side. The settled state is unknown
//!   from before the read until the answer to the write, so a run can stop anywhere and be repeated.
//!   No lock is held during a call: what changed meanwhile is settled by the next run. A page of
//!   departures locks the connection before the subscribers, in the order an erasure does.
//!   Only confirmed, consented subscribers are sent. "Subscribed" at Ecomail changes nothing here.
//! - **Leaving**: the later of the confirmation in the shop and the unsubscription at Ecomail
//!   decides; without a date, leaving does. A hard bounce or complaint there blocks our newsletters.
//! - **Hints** ([`hint`]): Ecomail's status message is unsigned, so it only marks an address to be
//!   read. What was missed is found by the hourly read of everybody who left ([`exchange`]).
//! - **Ending**: one last exchange that sends nobody new, then the key and the contacts are gone.
//! - **Erasure** ([`forget`]): the live connection deletes the contact in its account.
//! - **By hand** ([`EcomailState::by_hand`]): what the shop cannot do, because Ecomail refused it or
//!   the connection has ended, waits for the merchant ([`done_by_hand`]).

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum EcomailProblem {
    KeyRefused,
    ListGone,
    Unreachable,
    /// Too many calls: Ecomail said how long to wait (`wait_until`).
    AskedToWait,
}

/// An address Ecomail does not take. It is tried again once a day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EcomailRefusal {
    pub email: String,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum EcomailRemoval {
    /// An erased person: from the whole account.
    Delete,
    /// Somebody who left the shop: from the list.
    Unsubscribe,
}

/// A person the shop cannot remove at Ecomail: somebody has to do it there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EcomailByHand {
    pub id: Uuid,
    pub email: String,
    pub what: EcomailRemoval,
    /// The list of the connection the person belongs to.
    pub list: Option<String>,
    pub connected_from: DateTime<Utc>,
    /// Absent while the shop is still connected.
    pub connected_to: Option<DateTime<Utc>>,
    /// The last characters of the key of that connection.
    pub key_hint: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct EcomailState {
    pub connected: bool,
    /// The last characters of the stored key, to tell keys apart.
    pub key_hint: Option<String>,
    pub list: Option<EcomailList>,
    pub enabled: bool,
    /// The merchant ended the connection and its last exchange runs. It is given up at this time
    /// when Ecomail does not answer.
    pub ends_by: Option<DateTime<Utc>>,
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
    /// Up to 20 people to remove at Ecomail by hand, the oldest first.
    pub by_hand: Vec<EcomailByHand>,
    pub by_hand_total: i64,
    /// Up to 20 addresses Ecomail refused, the newest first.
    pub refused: Vec<EcomailRefusal>,
    pub refused_total: i64,
}

/// Absent fields keep their value. A key starts a connection; its list is chosen once.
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

fn conflict(code: &'static str, detail: &str) -> Error {
    let detail = detail.into();
    Error::Conflict { code, detail }
}

fn not_connected() -> Error {
    conflict("ecomail_not_connected", "enter the Ecomail API key first")
}

fn already_connected() -> Error {
    conflict(
        "ecomail_connected",
        "end this connection before you start another one",
    )
}

async fn stored_key(tx: &mut TenantTx, ecomail: &Ecomail) -> Result<Option<(Uuid, String)>, Error> {
    let live = sqlx::query!(
        r#"SELECT id, credentials AS "credentials!", end_by FROM ecomail_connections
           WHERE ended_at IS NULL"#
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(live) = live else {
        return Ok(None);
    };
    if live.end_by.is_some() {
        let detail = "the connection is ending; wait for it or end it now";
        return Err(conflict("ecomail_ending", detail));
    }
    let opened = Credentials::open(ecomail, tx.tenant_id(), &live.credentials)?;
    Ok(Some((live.id, opened.key)))
}

pub async fn state(
    tx: &mut TenantTx,
    ecomail: Option<&Ecomail>,
    for_admin: bool,
) -> Result<EcomailState, Error> {
    let removals = sqlx::query!(
        r#"SELECT count(*) FILTER (WHERE by_hand) AS "by_hand!",
                  count(*) FILTER (WHERE NOT by_hand) AS "waiting!"
           FROM ecomail_removals"#
    )
    .fetch_one(&mut **tx)
    .await?;
    let by_hand = sqlx::query_as!(
        EcomailByHand,
        r#"SELECT r.id, r.email, r.what AS "what: _", c.list_name AS list, c.key_hint,
                  coalesce(c.started_at, c.created_at) AS "connected_from!",
                  c.ended_at AS connected_to
           FROM ecomail_removals r JOIN ecomail_connections c ON c.id = r.connection_id
           WHERE r.by_hand ORDER BY r.id LIMIT $1"#,
        SHOWN
    )
    .fetch_all(&mut **tx)
    .await?;
    let Some(c) = sqlx::query!(
        r#"SELECT credentials AS "credentials!", key_hint, list_id, list_name, enabled, end_by,
                  wait_until, worked_at, problem AS "problem: EcomailProblem", problem_at,
                  (SELECT count(*) FROM ecomail_contacts WHERE settled = 'in') AS "sent!",
                  (SELECT count(refused) FROM ecomail_contacts) AS "refused!"
           FROM ecomail_connections WHERE ended_at IS NULL"#
    )
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(EcomailState {
            by_hand,
            by_hand_total: removals.by_hand,
            ..EcomailState::default()
        });
    };
    let tenant = tx.tenant_id();
    let callback_url = ecomail.filter(|_| for_admin).and_then(|e| {
        let opened = Credentials::open(e, tenant, &c.credentials);
        let opened = opened.inspect_err(|e| tracing::warn!(error = %e, "Ecomail not opened"));
        e.callback_url(tenant, &opened.ok()?.callback)
    });
    let refused = sqlx::query_as!(
        EcomailRefusal,
        r#"SELECT s.email, k.refused_at AS "at!"
           FROM ecomail_contacts k JOIN subscribers s ON s.id = k.subscriber_id
           WHERE k.refused IS NOT NULL AND k.refused_at IS NOT NULL
           ORDER BY k.refused_at DESC, s.email LIMIT $1"#,
        SHOWN
    )
    .fetch_all(&mut **tx)
    .await?;
    let list = c.list_id.zip(c.list_name);
    Ok(EcomailState {
        connected: true,
        key_hint: Some(c.key_hint),
        list: list.map(|(id, name)| EcomailList { id, name }),
        enabled: c.enabled,
        ends_by: c.end_by,
        callback_url,
        worked_at: c.worked_at,
        problem: c.problem,
        problem_at: c.problem_at,
        wait_until: c.wait_until.filter(|at| *at > Utc::now()),
        sent: c.sent,
        waiting: exchange::waiting(tx).await?,
        erasures_waiting: removals.waiting,
        by_hand,
        by_hand_total: removals.by_hand,
        refused,
        refused_total: c.refused,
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

async fn asked_list(
    ecomail: &Ecomail,
    key: &str,
    id: Option<i64>,
) -> Result<Option<EcomailList>, Error> {
    let lists = ecomail.lists(key).await.map_err(|no| match no {
        No::KeyRefused => Error::Validation {
            code: "ecomail_key_refused",
            detail: "Ecomail does not accept this API key".into(),
        }
        .in_field("key"),
        _ => Error::Unavailable("Ecomail does not answer".into()),
    })?;
    let Some(id) = id else {
        return Ok(None);
    };
    let found = lists.into_iter().find(|l| l.id == id);
    found.map(Some).ok_or_else(|| {
        Error::Validation {
            code: "unknown_ecomail_list",
            detail: "the Ecomail account has no such list".into(),
        }
        .in_field("list_id")
    })
}

pub async fn update(
    db: &PgPool,
    ecomail: &Ecomail,
    tenant: Uuid,
    actor: &str,
    input: &EcomailUpdate,
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let live = stored_key(&mut tx, ecomail).await?;
    tx.commit().await?;
    let (asked_of, key) = match (&input.key, live) {
        (Some(_), Some(_)) => return Err(already_connected()),
        (Some(raw), None) => (None, checked_key(raw)?.to_owned()),
        (None, live) => live
            .map(|(id, key)| (Some(id), key))
            .ok_or_else(not_connected)?,
    };
    let list = match (&input.key, input.list_id) {
        (None, None) => None,
        (_, id) => asked_list(ecomail, &key, id).await?,
    };

    let mut tx = tenant_tx(db, tenant).await?;
    if input.key.is_some() {
        let hint = key[key.len() - 4..].to_owned();
        let callback = capability::mint().token;
        let hash = capability::hash(&callback);
        let created = sqlx::query!(
            "INSERT INTO ecomail_connections (tenant_id, credentials, key_hint, callback_hash)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (tenant_id) WHERE ended_at IS NULL DO NOTHING",
            tenant,
            Credentials { key, callback }.seal(ecomail, tenant)?,
            hint,
            hash
        )
        .execute(&mut *tx)
        .await?;
        if created.rows_affected() == 0 {
            return Err(already_connected());
        }
    }
    let before = sqlx::query!(
        "SELECT id, list_id, list_name, enabled FROM ecomail_connections
         WHERE ended_at IS NULL AND end_by IS NULL FOR UPDATE"
    )
    .fetch_optional(&mut *tx)
    .await?
    .filter(|before| asked_of.is_none_or(|id| id == before.id))
    .ok_or_else(|| {
        let detail = "the connection was changed meanwhile; nothing was saved";
        conflict("ecomail_changed", detail)
    })?;
    if let (Some(old), Some(new)) = (before.list_id, &list)
        && old != new.id
    {
        let detail = "end this connection to use another list";
        return Err(conflict("ecomail_list_chosen", detail));
    }
    let list_name = before.list_name.or(list.as_ref().map(|l| l.name.clone()));
    let enabled = input.enabled.unwrap_or(before.enabled);
    if enabled && list_name.is_none() {
        return Err(conflict("ecomail_list_not_chosen", "choose a list first"));
    }
    sqlx::query!(
        "UPDATE ecomail_connections SET list_id = coalesce(list_id, $2),
             list_name = left($3, 200), enabled = $4,
             started_at = CASE WHEN $4 THEN coalesce(started_at, now()) ELSE started_at END
         WHERE id = $1",
        before.id,
        list.map(|l| l.id),
        list_name,
        enabled
    )
    .execute(&mut *tx)
    .await?;
    if enabled && !before.enabled {
        exchange::from_the_start(&mut tx).await?;
    }
    audit::record(
        &mut tx,
        actor,
        "ecomail.updated",
        "ecomail",
        None,
        &json!({ "new_key": input.key.is_some(), "list": list_name, "enabled": enabled }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn check(db: &PgPool, ecomail: &Ecomail, tenant: Uuid) -> Result<EcomailCheck, Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let key = stored_key(&mut tx, ecomail).await?;
    tx.commit().await?;
    let (id, key) = key.ok_or_else(not_connected)?;
    let (result, lists) = match ecomail.lists(&key).await {
        Ok(lists) => (EcomailCheckResult::Passed, lists),
        Err(No::KeyRefused) => (EcomailCheckResult::Refused, Vec::new()),
        Err(_) => (EcomailCheckResult::Unreachable, Vec::new()),
    };
    if result == EcomailCheckResult::Passed {
        let mut tx = tenant_tx(db, tenant).await?;
        sqlx::query!(
            "UPDATE ecomail_connections SET wait_until = NULL
             WHERE id = $1 AND problem IS DISTINCT FROM 'asked_to_wait'",
            id
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
    }
    Ok(EcomailCheck { result, lists })
}

/// Nobody new is sent from here on. One last exchange follows, unless it has to end `now`.
pub async fn end(tx: &mut TenantTx, actor: &str, now: bool) -> Result<(), Error> {
    let live = sqlx::query!(
        "SELECT id, started_at, end_by FROM ecomail_connections WHERE ended_at IS NULL FOR UPDATE"
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(live) = live.filter(|live| now || live.end_by.is_none()) else {
        return Ok(());
    };
    let used = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM ecomail_removals WHERE connection_id = $1) AS "used!""#,
        live.id
    )
    .fetch_one(&mut **tx)
    .await?;
    if live.started_at.is_none() && !used {
        sqlx::query!("DELETE FROM ecomail_connections WHERE id = $1", live.id)
            .execute(&mut **tx)
            .await?;
    } else if now {
        exchange::finish(tx, live.id).await?;
    } else {
        sqlx::query!(
            "UPDATE ecomail_connections SET enabled = false, end_by = now() + make_interval(secs => $2)
             WHERE id = $1",
            live.id,
            exchange::PATIENCE_SECONDS
        )
        .execute(&mut **tx)
        .await?;
        exchange::from_the_start(tx).await?;
    }
    let detail = json!({ "now": now });
    audit::record(tx, actor, "ecomail.removed", "ecomail", None, &detail).await?;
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
        "INSERT INTO ecomail_contacts (tenant_id, subscriber_id, look_at)
         SELECT s.tenant_id, s.id, now()
         FROM ecomail_connections c JOIN subscribers s ON s.tenant_id = c.tenant_id
         WHERE c.callback_hash = $2 AND c.enabled AND s.email = $1 AND s.status = 'subscribed'
         FOR SHARE OF c FOR KEY SHARE OF s
         ON CONFLICT (tenant_id, subscriber_id) DO UPDATE SET look_at = now()",
        email,
        capability::hash(secret)
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Before the subscribers of an erased person are deleted. The live connection deletes the contact;
/// for each earlier one that still ran after the person subscribed, the merchant has to. Returns
/// how many entries for the merchant name the person.
pub(crate) async fn forget(
    tx: &mut TenantTx,
    email: &str,
    customer: Option<Uuid>,
) -> Result<i64, Error> {
    sqlx::query!("SELECT id FROM ecomail_connections WHERE ended_at IS NULL FOR SHARE")
        .fetch_optional(&mut **tx)
        .await?;
    sqlx::query!(
        "INSERT INTO ecomail_removals (tenant_id, connection_id, email, by_hand)
         SELECT DISTINCT c.tenant_id, c.id, p.email, c.ended_at IS NOT NULL
         FROM ecomail_connections c,
              (SELECT $1 AS email, NULL::timestamptz AS since
               UNION ALL
               SELECT email, CASE WHEN confirmed_at IS NOT NULL THEN created_at END
               FROM subscribers WHERE email = $1 OR customer_id = $2) p
         WHERE c.ended_at IS NULL OR (c.started_at IS NOT NULL AND c.ended_at > p.since)
         ON CONFLICT (tenant_id, connection_id, email)
             DO UPDATE SET what = 'delete', by_hand = EXCLUDED.by_hand,
                 id = CASE ecomail_removals.what WHEN 'delete' THEN ecomail_removals.id
                      ELSE EXCLUDED.id END",
        email,
        customer
    )
    .execute(&mut **tx)
    .await?;
    let by_hand = sqlx::query_scalar!(
        r#"WITH named AS (
               UPDATE ecomail_removals SET what = 'delete',
                   id = CASE what WHEN 'delete' THEN id ELSE platform.uuid_v7() END
               WHERE email = $1 OR email IN (SELECT email FROM subscribers WHERE customer_id = $2)
               RETURNING by_hand)
           SELECT count(*) FILTER (WHERE by_hand) AS "n!" FROM named"#,
        email,
        customer
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(by_hand)
}

/// The merchant says that an entry of [`EcomailState::by_hand`] is done at Ecomail.
pub async fn done_by_hand(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<(), Error> {
    let done = sqlx::query!("DELETE FROM ecomail_removals WHERE id = $1 AND by_hand", id)
        .execute(&mut **tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(Error::NotFound);
    }
    let detail = json!({});
    audit::record(tx, actor, "ecomail.done_by_hand", "ecomail", None, &detail).await?;
    Ok(())
}
