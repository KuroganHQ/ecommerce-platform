//! Outbound webhooks (spec §8.5, A21).
//!
//! A subscription names a URL and the events it wants. Every matching outbox event becomes
//! one delivery per subscription ([`fanout`]); a delivery is POSTed as JSON through the
//! SSRF-safe client with
//! `X-Signature: t=<unix seconds>,v1=<hex HMAC-SHA256(secret, "<t>.<raw body>")>`
//! (the key is the whole `whsec_…` secret string), `X-Webhook-Id: <delivery id>` (receivers
//! dedupe on it) and `X-Webhook-Event: <type>`. Any 2xx is success. Failures retry with
//! exponential backoff (30 s doubling, capped at 6 h) inside a 24 h window, the last attempt at
//! the window's end, then the delivery is `dead`; staff can redeliver, which opens a new
//! window. Secrets are encrypted at rest and shown only when created or rotated.

use std::time::Duration;

use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit, Mac};
use platform::Error;
use platform::crypto::SecretBox;
use platform::db::{TenantTx, tenant_tx};
use platform::http::SafeClient;
use platform::queue::{self, NewJob};

use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::PgPool;
use utoipa::ToSchema;
use utoipa::openapi::schema::{Array, ArrayBuilder, ObjectBuilder, Type};
use uuid::Uuid;

use crate::audit;

/// Event types a subscription can ask for (§8.5).
pub const EVENTS: [&str; 10] = [
    "order.created",
    "order.paid",
    "order.cancelled",
    "order.shipped",
    "order.refunded",
    "product.created",
    "product.updated",
    "product.deleted",
    "inventory.changed",
    "customer.created",
];
/// Event, field of its message, and why that is personal data.
pub const PERSONAL_DATA: [(&str, &str, &str); 1] = [(
    "order.shipped",
    "tracking_number",
    "the carrier shows with it where the parcel of a customer goes",
)];
/// One outbox event → deliveries for the matching subscriptions.
pub const FANOUT_JOB: &str = "webhooks.fanout";
/// One delivery attempt.
pub const DELIVER_JOB: &str = "webhooks.deliver";
/// Retries stop this long after the first attempt (or a redelivery).
pub const RETRY_WINDOW: Duration = Duration::from_secs(24 * 3600);
const MAX_SUBSCRIPTIONS: i64 = 20;
const PAGE_MAX: i64 = 100;
/// A21: 10 s per attempt; the answer is read (at most 1 MB) and dropped.
const RESPONSE_LIMITS: platform::http::Limits = platform::http::Limits {
    max_bytes: 1024 * 1024,
    timeout: Duration::from_secs(10),
};

/// Delivery dependencies: the secret box and the SSRF-safe client (A21).
#[derive(Clone)]
pub struct Webhooks {
    pub secrets: SecretBox,
    pub http: SafeClient,
    /// Production refuses plain-http endpoints.
    pub require_https: bool,
}

pub(crate) fn events_schema() -> Array {
    let mut personal = serde_json::Map::new();
    for (event, field, why) in PERSONAL_DATA {
        let fields = personal.entry(event).or_insert_with(|| json!({}));
        fields[field] = json!(why);
    }
    let extensions = [("x-personal-data", Value::Object(personal))];
    let names = ObjectBuilder::new()
        .schema_type(Type::String)
        .enum_values(Some(EVENTS))
        .extensions(Some(extensions.into_iter().collect()));
    ArrayBuilder::new().items(names).build()
}

pub fn is_event(t: &str) -> bool {
    EVENTS.contains(&t)
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Subscription {
    pub id: Uuid,
    pub url: String,
    pub events: Vec<String>,
    pub description: String,
    pub active: bool,
    /// The secret's last characters, to tell secrets apart; empty for an app.
    pub secret_hint: String,
    /// The installed app it belongs to. Only the app's page can end it, and nobody can edit it.
    pub app: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SubscriptionList {
    pub items: Vec<Subscription>,
    /// Event types a subscription can ask for.
    pub event_types: Vec<String>,
}

/// Returned by create and rotate only: the signing secret is never shown again.
#[derive(Debug, Serialize, ToSchema)]
pub struct SubscriptionWithSecret {
    pub subscription: Subscription,
    pub secret: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewSubscription {
    pub url: String,
    pub events: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default = "yes")]
    pub active: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SubscriptionUpdate {
    pub url: Option<String>,
    pub events: Option<Vec<String>>,
    pub description: Option<String>,
    pub active: Option<bool>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Delivery {
    pub id: Uuid,
    pub subscription_id: Uuid,
    /// Outbox event id (the payload's `id` is `evt_<event_id>`).
    pub event_id: i64,
    pub event_type: String,
    /// `pending`, `retrying`, `succeeded` or `dead`.
    pub status: String,
    pub attempts: i32,
    pub response_code: Option<i32>,
    pub last_error: Option<String>,
    pub next_at: Option<DateTime<Utc>>,
    pub delivered_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub payload: Value,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeliveryPage {
    pub items: Vec<Delivery>,
    /// Pass as `cursor` for the next (older) page; absent on the last page.
    pub next_cursor: Option<Uuid>,
}

fn invalid(code: &'static str, detail: impl Into<String>) -> Error {
    Error::Validation {
        code,
        detail: detail.into(),
    }
}

pub(crate) fn check_url(url: &str, require_https: bool) -> Result<String, Error> {
    let url = url.trim();
    if !(10..=2048).contains(&url.len()) {
        return Err(invalid("invalid_url", "the URL must be 10-2048 characters"));
    }
    let parsed = reqwest::Url::parse(url)
        .ok()
        .filter(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.username().is_empty()
                && u.password().is_none()
                && u.host_str().is_some_and(|h| !h.is_empty())
        })
        .ok_or_else(|| {
            invalid(
                "invalid_url",
                "an http(s) URL without credentials is required",
            )
        })?;
    if require_https && parsed.scheme() != "https" {
        return Err(invalid("invalid_url", "webhook URLs must use https"));
    }
    // Literal private addresses are refused right away; host names are checked on every
    // delivery (their addresses can change).
    let host = parsed.host_str().unwrap_or_default();
    if let Ok(ip) = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<std::net::IpAddr>()
        && !platform::http::is_public(ip)
    {
        return Err(invalid(
            "invalid_url",
            "the URL points to a private address",
        ));
    }
    Ok(url.to_owned())
}

pub(crate) fn check_events(events: &[String]) -> Result<Vec<String>, Error> {
    let mut out: Vec<String> = Vec::new();
    for e in events {
        if !is_event(e) {
            return Err(invalid(
                "invalid_events",
                format!("unknown event type {e:?}"),
            ));
        }
        if !out.contains(e) {
            out.push(e.clone());
        }
    }
    if out.is_empty() {
        return Err(invalid("invalid_events", "choose at least one event type"));
    }
    Ok(out)
}

fn check_description(d: &str) -> Result<String, Error> {
    let d = d.trim();
    if d.chars().count() > 200 {
        return Err(invalid("invalid_description", "at most 200 characters"));
    }
    Ok(d.to_owned())
}

fn aad(id: Uuid) -> Vec<u8> {
    format!("webhook:{id}").into_bytes()
}

fn new_secret() -> String {
    format!("whsec_{}", hex::encode(rand::random::<[u8; 32]>()))
}

fn hint(secret: &str) -> String {
    secret[secret.len().saturating_sub(4)..].to_owned()
}

async fn get(tx: &mut TenantTx, id: Uuid) -> Result<Subscription, Error> {
    sqlx::query_as!(
        Subscription,
        r#"SELECT s.id, s.url, s.events, s.description, s.active, s.secret_hint, r.name AS "app?",
                  s.created_at, s.updated_at
           FROM webhook_subscriptions s
           LEFT JOIN app_installations i ON i.id = s.installation_id
           LEFT JOIN platform.app_revisions r ON r.id = i.revision_id
           WHERE s.id = $1"#,
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)
}

async fn editable(tx: &mut TenantTx, id: Uuid) -> Result<Subscription, Error> {
    let found = get(tx, id).await?;
    if found.app.is_some() {
        return Err(Error::Conflict {
            code: "webhook_of_app",
            detail: "it belongs to an installed app".into(),
        });
    }
    Ok(found)
}

pub async fn list(tx: &mut TenantTx) -> Result<SubscriptionList, Error> {
    let items = sqlx::query_as!(
        Subscription,
        r#"SELECT s.id, s.url, s.events, s.description, s.active, s.secret_hint, r.name AS "app?",
                  s.created_at, s.updated_at
           FROM webhook_subscriptions s
           LEFT JOIN app_installations i ON i.id = s.installation_id
           LEFT JOIN platform.app_revisions r ON r.id = i.revision_id
           ORDER BY s.created_at, s.id"#
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(SubscriptionList {
        items,
        event_types: EVENTS.iter().map(|e| (*e).to_owned()).collect(),
    })
}

pub async fn create(
    tx: &mut TenantTx,
    hooks: &Webhooks,
    actor: &str,
    input: &NewSubscription,
) -> Result<SubscriptionWithSecret, Error> {
    let url = check_url(&input.url, hooks.require_https)?;
    let events = check_events(&input.events)?;
    let description = check_description(&input.description)?;
    let count = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM webhook_subscriptions WHERE installation_id IS NULL"#
    )
    .fetch_one(&mut **tx)
    .await?;
    if count >= MAX_SUBSCRIPTIONS {
        return Err(Error::Conflict {
            code: "too_many_subscriptions",
            detail: format!("at most {MAX_SUBSCRIPTIONS} webhook subscriptions"),
        });
    }
    let id = crate::id::new_id();
    let secret = new_secret();
    sqlx::query!(
        "INSERT INTO webhook_subscriptions
             (id, tenant_id, url, events, description, secret_ciphertext, secret_hint, active)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        id,
        tx.tenant_id(),
        url,
        &events,
        description,
        hooks.secrets.seal(secret.as_bytes(), &aad(id)),
        hint(&secret),
        input.active
    )
    .execute(&mut **tx)
    .await?;
    let subscription = get(tx, id).await?;
    audit::record(
        tx,
        actor,
        "webhook.created",
        "webhook_subscription",
        Some(&id.to_string()),
        &json!({ "after": subscription }),
    )
    .await?;
    Ok(SubscriptionWithSecret {
        subscription,
        secret,
    })
}

pub async fn update(
    tx: &mut TenantTx,
    hooks: &Webhooks,
    actor: &str,
    id: Uuid,
    input: &SubscriptionUpdate,
) -> Result<Subscription, Error> {
    let before = editable(tx, id).await?;
    let url = match &input.url {
        Some(u) => check_url(u, hooks.require_https)?,
        None => before.url.clone(),
    };
    let events = match &input.events {
        Some(e) => check_events(e)?,
        None => before.events.clone(),
    };
    let description = match &input.description {
        Some(d) => check_description(d)?,
        None => before.description.clone(),
    };
    sqlx::query!(
        "UPDATE webhook_subscriptions
         SET url = $2, events = $3, description = $4, active = $5, updated_at = now()
         WHERE id = $1",
        id,
        url,
        &events,
        description,
        input.active.unwrap_or(before.active)
    )
    .execute(&mut **tx)
    .await?;
    let after = get(tx, id).await?;
    audit::record(
        tx,
        actor,
        "webhook.updated",
        "webhook_subscription",
        Some(&id.to_string()),
        &json!({ "before": before, "after": after }),
    )
    .await?;
    Ok(after)
}

pub async fn delete(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<(), Error> {
    let before = editable(tx, id).await?;
    sqlx::query!("DELETE FROM webhook_subscriptions WHERE id = $1", id)
        .execute(&mut **tx)
        .await?;
    audit::record(
        tx,
        actor,
        "webhook.deleted",
        "webhook_subscription",
        Some(&id.to_string()),
        &json!({ "before": before }),
    )
    .await?;
    Ok(())
}

/// A new secret; the old one stops working at once.
pub async fn rotate_secret(
    tx: &mut TenantTx,
    hooks: &Webhooks,
    actor: &str,
    id: Uuid,
) -> Result<SubscriptionWithSecret, Error> {
    editable(tx, id).await?;
    let secret = new_secret();
    sqlx::query!(
        "UPDATE webhook_subscriptions
         SET secret_ciphertext = $2, secret_hint = $3, updated_at = now() WHERE id = $1",
        id,
        hooks.secrets.seal(secret.as_bytes(), &aad(id)),
        hint(&secret)
    )
    .execute(&mut **tx)
    .await?;
    let subscription = get(tx, id).await?;
    audit::record(
        tx,
        actor,
        "webhook.secret_rotated",
        "webhook_subscription",
        Some(&id.to_string()),
        &json!({ "secret_hint": subscription.secret_hint }),
    )
    .await?;
    Ok(SubscriptionWithSecret {
        subscription,
        secret,
    })
}

pub(crate) async fn subscribe_app(
    tx: &mut TenantTx,
    installation: Uuid,
    url: &str,
    events: &[String],
) -> Result<(), Error> {
    sqlx::query!(
        "DELETE FROM webhook_subscriptions
         WHERE installation_id = $1 AND (url <> $2 OR events <> $3)",
        installation,
        url,
        events
    )
    .execute(&mut **tx)
    .await?;
    if events.is_empty() {
        return Ok(());
    }
    sqlx::query!(
        "INSERT INTO webhook_subscriptions
             (id, tenant_id, url, events, secret_hint, installation_id)
         VALUES ($1, $2, $3, $4, '', $5)
         ON CONFLICT (tenant_id, installation_id) DO NOTHING",
        crate::id::new_id(),
        tx.tenant_id(),
        url,
        events,
        installation
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(crate) async fn unsubscribe_app(tx: &mut TenantTx, installation: Uuid) -> Result<(), Error> {
    sqlx::query!(
        "DELETE FROM webhook_subscriptions WHERE installation_id = $1",
        installation
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

const DELIVERY_STATUSES: [&str; 4] = ["pending", "retrying", "succeeded", "dead"];

/// Deliveries newest first, optionally of one subscription or in one status.
pub async fn deliveries(
    tx: &mut TenantTx,
    subscription: Option<Uuid>,
    status: Option<&str>,
    cursor: Option<Uuid>,
    limit: i64,
) -> Result<DeliveryPage, Error> {
    if status.is_some_and(|s| !DELIVERY_STATUSES.contains(&s)) {
        return Err(invalid("invalid_status", "unknown delivery status"));
    }
    let limit = limit.clamp(1, PAGE_MAX);
    let mut items = sqlx::query_as!(
        Delivery,
        "SELECT id, subscription_id, event_id, event_type, status, attempts, response_code,
                last_error, next_at, delivered_at, created_at, payload
         FROM webhook_deliveries
         WHERE ($1::uuid IS NULL OR subscription_id = $1) AND ($2::uuid IS NULL OR id < $2)
           AND ($4::text IS NULL OR status = $4)
         ORDER BY id DESC LIMIT $3",
        subscription,
        cursor,
        limit + 1,
        status
    )
    .fetch_all(&mut **tx)
    .await?;
    let more = items.len() > usize::try_from(limit).unwrap_or(usize::MAX);
    items.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let next_cursor = if more {
        items.last().map(|d| d.id)
    } else {
        None
    };
    Ok(DeliveryPage { items, next_cursor })
}

/// The job of one attempt. Its key names the retry window, so a redelivery (new window) never
/// collides with a job of an earlier window. Infrastructure failures (database, missing
/// `SECRETS_KEY`) are retried by the queue for well over the 24 h window (50 attempts, backoff
/// up to an hour); an attempt started after the window ends records the delivery as `dead`.
fn deliver_job(
    tenant: Uuid,
    delivery: Uuid,
    attempt: i32,
    window: DateTime<Utc>,
    run_at: Option<DateTime<Utc>>,
) -> NewJob<'static> {
    let mut job = NewJob::new(
        DELIVER_JOB,
        json!({ "delivery_id": delivery, "attempt": attempt, "window": window }),
    );
    job.tenant_id = Some(tenant);
    job.run_at = run_at;
    job.max_attempts = 50;
    job.idempotency_key = Some(format!(
        "webhook:{delivery}:{}:{attempt}",
        window.timestamp_micros()
    ));
    job
}

/// Sends a delivery again now, with a fresh 24 h retry window: a finished one (succeeded or
/// dead), or one whose next attempt is over an hour overdue (its job was lost).
pub async fn redeliver(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<Delivery, Error> {
    let row = sqlx::query!(
        "UPDATE webhook_deliveries
         SET status = CASE WHEN attempts = 0 THEN 'pending' ELSE 'retrying' END,
             next_at = now(), window_started_at = now(), updated_at = now()
         WHERE id = $1
           AND (status IN ('succeeded', 'dead')
                OR (status IN ('pending', 'retrying') AND next_at < now() - interval '1 hour'))
         RETURNING attempts, window_started_at",
        id
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return match sqlx::query_scalar!("SELECT id FROM webhook_deliveries WHERE id = $1", id)
            .fetch_optional(&mut **tx)
            .await?
        {
            None => Err(Error::NotFound),
            Some(_) => Err(Error::Conflict {
                code: "delivery_in_progress",
                detail: "the delivery is still being retried".into(),
            }),
        };
    };
    let job = deliver_job(
        tx.tenant_id(),
        id,
        row.attempts + 1,
        row.window_started_at,
        None,
    );
    queue::enqueue(&mut **tx, &job).await?;
    audit::record(
        tx,
        actor,
        "webhook.redelivered",
        "webhook_delivery",
        Some(&id.to_string()),
        &json!({}),
    )
    .await?;
    let page = sqlx::query_as!(
        Delivery,
        "SELECT id, subscription_id, event_id, event_type, status, attempts, response_code,
                last_error, next_at, delivered_at, created_at, payload
         FROM webhook_deliveries WHERE id = $1",
        id
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(page)
}

/// Worker step for [`FANOUT_JOB`]: a delivery (+ its first job) per active subscription that
/// wants the event. Idempotent: one delivery per subscription and event.
pub async fn fanout(
    db: &PgPool,
    tenant: Uuid,
    event_id: i64,
    event_type: &str,
    data: &Value,
) -> Result<usize, Error> {
    if !is_event(event_type) {
        return Ok(0);
    }
    let mut tx = tenant_tx(db, tenant).await?;
    let body = json!({
        "id": format!("evt_{event_id}"),
        "type": event_type,
        "created_at": Utc::now(),
        "shop_id": tenant,
        "data": data,
    });
    let created = sqlx::query!(
        "INSERT INTO webhook_deliveries (tenant_id, subscription_id, event_id, event_type, payload,
                                         next_at)
         SELECT s.tenant_id, s.id, $1, $2,
                CASE WHEN s.installation_id IS NULL THEN $3::jsonb
                ELSE $3::jsonb || jsonb_build_object('installation_id', s.installation_id) END,
                now()
         FROM webhook_subscriptions s
         WHERE s.active AND $2 = ANY (s.events) AND NOT EXISTS (
             SELECT FROM app_installations i JOIN platform.apps a ON a.id = i.app_id
             WHERE i.id = s.installation_id AND a.suspended_at IS NOT NULL)
         ON CONFLICT (tenant_id, subscription_id, event_id) DO NOTHING
         RETURNING id, window_started_at",
        event_id,
        event_type,
        body
    )
    .fetch_all(&mut *tx)
    .await?;
    for d in &created {
        queue::enqueue(
            &mut *tx,
            &deliver_job(tenant, d.id, 1, d.window_started_at, None),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(created.len())
}

/// `X-Signature` for `body` sent at `ts` (Unix seconds).
pub fn signature(secret: &str, ts: i64, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .unwrap_or_else(|_| unreachable!("HMAC accepts keys of any length"));
    mac.update(ts.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    format!("t={ts},v1={}", hex::encode(mac.finalize().into_bytes()))
}

/// Delay before attempt `attempt + 1`: 30 s doubling, capped at 6 h.
pub fn retry_delay(attempt: i32) -> Duration {
    let exp = u32::try_from(attempt.saturating_sub(1).clamp(0, 20)).unwrap_or(20);
    Duration::from_secs(30)
        .saturating_mul(2u32.saturating_pow(exp))
        .min(Duration::from_secs(6 * 3600))
}

/// What happened to one attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attempt {
    Succeeded,
    /// Scheduled again at the given time.
    Retrying(DateTime<Utc>),
    Dead,
    /// The job is stale (another attempt was recorded, or the delivery finished).
    Skipped,
}

/// Next state after a failed attempt: retry inside the window (the last one at its end),
/// otherwise dead.
pub fn after_failure(
    attempt: i32,
    window_started: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let end = window_started + chrono::Duration::from_std(RETRY_WINDOW).unwrap_or_default();
    if now >= end {
        return None;
    }
    let delay = chrono::Duration::from_std(retry_delay(attempt)).unwrap_or_default();
    Some((now + delay).min(end))
}

pub(crate) async fn send(
    hooks: &Webhooks,
    url: &str,
    secret: &str,
    id: Uuid,
    event_type: &str,
    payload: &Value,
) -> Result<i32, (Option<i32>, String)> {
    let failed = |why: String| (None, why);
    let body = serde_json::to_vec(payload).map_err(|e| failed(e.to_string()))?;
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static("commerce-platform-webhooks/1"),
    );
    for (k, v) in [
        (
            "x-signature",
            signature(secret, Utc::now().timestamp(), &body),
        ),
        ("x-webhook-id", id.to_string()),
        ("x-webhook-event", event_type.to_owned()),
    ] {
        let value = HeaderValue::from_str(&v).map_err(|e| failed(e.to_string()))?;
        headers.insert(k, value);
    }
    match hooks.http.post(url, headers, body, RESPONSE_LIMITS).await {
        Ok(code) if (200..300).contains(&code) => Ok(i32::from(code)),
        Ok(code) => Err((Some(i32::from(code)), format!("HTTP {code}"))),
        Err(e) => Err(failed(e.to_string())),
    }
}

/// Worker step for [`DELIVER_JOB`]: one HTTP attempt of one retry window, recorded with a
/// compare-and-set on `attempts` and the window, so neither a duplicate job nor a job of an
/// earlier window (after a redelivery) can record anything. A crash between sending and
/// recording re-sends the same attempt (at-least-once; receivers dedupe on `X-Webhook-Id`).
pub async fn deliver(
    db: &PgPool,
    hooks: &Webhooks,
    tenant: Uuid,
    id: Uuid,
    attempt: i32,
    window: DateTime<Utc>,
) -> Result<Attempt, Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let row = sqlx::query!(
        r#"SELECT d.status, d.attempts, d.payload, d.event_type, d.window_started_at,
                  s.id AS subscription_id, s.url, s.secret_ciphertext,
                  s.active AND a.suspended_at IS NULL AS "active!",
                  a.id AS "app_id?", a.signing_secret AS "signing_secret?"
           FROM webhook_deliveries d
           JOIN webhook_subscriptions s ON s.tenant_id = d.tenant_id AND s.id = d.subscription_id
           LEFT JOIN app_installations i ON i.id = s.installation_id
           LEFT JOIN platform.apps a ON a.id = i.app_id
           WHERE d.id = $1"#,
        id
    )
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let Some(row) = row else {
        return Ok(Attempt::Skipped); // subscription deleted
    };
    if !matches!(row.status.as_str(), "pending" | "retrying")
        || row.attempts + 1 != attempt
        || row.window_started_at != window
    {
        return Ok(Attempt::Skipped);
    }

    let window_end =
        row.window_started_at + chrono::Duration::from_std(RETRY_WINDOW).unwrap_or_default();
    let outcome = if Utc::now() >= window_end {
        // A late job (queue backlog, worker outage): never send after the window.
        Err((
            None,
            "the 24 h retry window ended before this attempt ran".to_owned(),
        ))
    } else if hooks.require_https && !row.url.starts_with("https://") {
        Err((None, "webhook URLs must use https".to_owned()))
    } else if row.active {
        let secret = match (row.secret_ciphertext, row.app_id, row.signing_secret) {
            (Some(own), _, _) => {
                let secret = hooks
                    .secrets
                    .open(&own, &aad(row.subscription_id))
                    .map_err(|e| Error::Internal(e.to_string()))?;
                String::from_utf8(secret).map_err(|e| Error::Internal(e.to_string()))?
            }
            (None, Some(app), Some(sealed)) => {
                crate::apps::open_signing_secret(&hooks.secrets, app, &sealed)?
            }
            _ => return Err(Error::Internal(format!("delivery {id} has no secret"))),
        };
        send(hooks, &row.url, &secret, id, &row.event_type, &row.payload).await
    } else {
        Err((None, "subscription is disabled".to_owned()))
    };

    let now = Utc::now();
    let mut tx = tenant_tx(db, tenant).await?;
    let result = match outcome {
        Ok(code) => sqlx::query!(
            "UPDATE webhook_deliveries
                 SET status = 'succeeded', attempts = $2, response_code = $3, last_error = NULL,
                     next_at = NULL, delivered_at = now(), updated_at = now()
                 WHERE id = $1 AND attempts = $2 - 1 AND status IN ('pending', 'retrying')
                   AND window_started_at = $4",
            id,
            attempt,
            code,
            window
        )
        .execute(&mut *tx)
        .await?
        .rows_affected()
        .eq(&1)
        .then_some(Attempt::Succeeded),
        Err((code, error)) => {
            let next = after_failure(attempt, row.window_started_at, now);
            let status = if next.is_some() { "retrying" } else { "dead" };
            let error: String = error.chars().take(500).collect();
            let recorded = sqlx::query!(
                "UPDATE webhook_deliveries
                 SET status = $3, attempts = $2, response_code = $4, last_error = $5,
                     next_at = $6, updated_at = now()
                 WHERE id = $1 AND attempts = $2 - 1 AND status IN ('pending', 'retrying')
                   AND window_started_at = $7",
                id,
                attempt,
                status,
                code,
                error,
                next,
                window
            )
            .execute(&mut *tx)
            .await?
            .rows_affected()
                == 1;
            if recorded && let Some(at) = next {
                let job = deliver_job(tenant, id, attempt + 1, row.window_started_at, Some(at));
                queue::enqueue(&mut *tx, &job).await?;
            }
            recorded.then_some(match next {
                Some(at) => Attempt::Retrying(at),
                None => Attempt::Dead,
            })
        }
    };
    tx.commit().await?;
    Ok(result.unwrap_or(Attempt::Skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_matches_a_reference_vector() {
        // echo -n '1700000000.{"a":1}' | openssl dgst -sha256 -hmac 'whsec_test'
        assert_eq!(
            signature("whsec_test", 1_700_000_000, br#"{"a":1}"#),
            "t=1700000000,v1=38877139021993b830af32feea6e18a8da83eb2f6e49ee50bd9e4cf4ca4d3789"
        );
    }

    #[test]
    fn retries_back_off_and_stop_after_the_window() {
        assert_eq!(retry_delay(1), Duration::from_secs(30));
        assert_eq!(retry_delay(2), Duration::from_secs(60));
        assert_eq!(retry_delay(11), Duration::from_secs(6 * 3600));
        let start = Utc::now();
        let first = after_failure(1, start, start).unwrap();
        assert_eq!(first - start, chrono::Duration::seconds(30));
        let late = start + chrono::Duration::hours(23);
        assert_eq!(
            after_failure(12, start, late).unwrap(),
            start + chrono::Duration::hours(24),
            "the last retry lands at the end of the window"
        );
        assert_eq!(
            after_failure(13, start, start + chrono::Duration::hours(24)),
            None
        );
    }

    #[test]
    fn validates_urls_and_events() {
        assert!(check_url("https://hooks.example.com/x", true).is_ok());
        assert!(check_url("http://hooks.example.com/x", true).is_err());
        assert!(check_url("http://hooks.example.com/x", false).is_ok());
        assert!(check_url("https://10.0.0.1/x", false).is_err());
        assert!(check_url("https://[::1]/x", false).is_err());
        assert!(check_url("https://u:p@example.com/x", false).is_err());
        assert_eq!(
            check_events(&["order.paid".into(), "order.paid".into()]).unwrap(),
            ["order.paid"]
        );
        assert!(check_events(&[]).is_err());
        assert!(check_events(&["order.exception".into()]).is_err());
    }
}
