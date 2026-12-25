//! Messages of the payment providers: stored once, processed by a job, applied to the attempt or
//! refund they name. A provider checks the signature and translates; what counts is decided here.

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

use super::provider::ProviderKind;
use crate::orders;
use crate::payments::{self, AttemptStatus, Outcome, RefundStatus};

/// Processes one stored provider event (payload `{"id": <provider_events.id>}`).
pub const EVENT_JOB: &str = "payments.provider_event";

/// A message whose signature was checked.
pub(crate) struct Message {
    /// Unique at the provider: the same id again is the same message.
    pub id: String,
    pub kind: String,
    pub account: Option<String>,
    pub livemode: bool,
    pub payload: Value,
}

/// Stores a message and enqueues its processing. `false`: it was stored before.
pub(crate) async fn store(
    db: &sqlx::PgPool,
    provider: ProviderKind,
    message: Message,
) -> Result<bool, Error> {
    let mut tx = db.begin().await?;
    let stored = sqlx::query_scalar!(
        "INSERT INTO platform.provider_events (provider, event_id, type, account, livemode, payload)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (provider, event_id) DO NOTHING
         RETURNING id",
        provider.as_str(),
        message.id,
        message.kind,
        message.account.as_deref().map(|a| a.chars().take(255).collect::<String>()),
        message.livemode,
        message.payload
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(id) = stored else {
        tx.commit().await?;
        return Ok(false);
    };
    let mut job = platform::queue::NewJob::new(EVENT_JOB, json!({ "id": id }));
    job.idempotency_key = Some(format!("provider_event:{id}"));
    platform::queue::enqueue(&mut *tx, &job).await?;
    tx.commit().await?;
    Ok(true)
}

/// What processing decided (stored on the event).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Processed {
    Applied(String),
    Ignored(String),
    Rejected(String),
}

impl Processed {
    fn parts(&self) -> (&'static str, &str) {
        match self {
            Self::Applied(d) => ("applied", d),
            Self::Ignored(d) => ("ignored", d),
            Self::Rejected(d) => ("rejected", d),
        }
    }
}

/// Processes a stored event once (A11). Mismatches are recorded as `rejected` and never
/// applied; database errors are returned so the job retries.
pub async fn process_event(db: &sqlx::PgPool, id: Uuid) -> Result<Processed, Error> {
    let ev = sqlx::query!(
        "SELECT provider, event_id, type, account, livemode, payload, processed_at, outcome, detail
         FROM platform.provider_events WHERE id = $1",
        id
    )
    .fetch_optional(db)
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
    let provider = ProviderKind::parse(&ev.provider)?;
    let message = Message {
        id: ev.event_id,
        kind: ev.r#type,
        account: ev.account,
        livemode: ev.livemode,
        payload: ev.payload,
    };
    let tenant = match &message.account {
        Some(a) => provider.tenant_of(db, a).await?,
        None => None,
    };
    let Some(tenant_id) = tenant else {
        let outcome = Processed::Rejected("no connected account of a tenant".into());
        let mut t = db.begin().await?;
        finish(&mut t, id, None, &outcome).await?;
        t.commit().await?;
        return Ok(outcome);
    };
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    // Serializes concurrent deliveries of the same stored event.
    let open = sqlx::query_scalar!(
        "SELECT processed_at IS NULL AS \"open!\" FROM platform.provider_events
         WHERE id = $1 FOR UPDATE",
        id
    )
    .fetch_one(&mut *tx)
    .await?;
    if !open {
        tx.commit().await?;
        return Box::pin(process_event(db, id)).await;
    }
    let outcome = provider.apply(&mut tx, &message).await?;
    if let Processed::Rejected(reason) = &outcome {
        tracing::warn!(event = %id, provider = provider.as_str(), reason, "provider event rejected");
    }
    finish(&mut tx, id, Some(tenant_id), &outcome).await?;
    tx.commit().await?;
    Ok(outcome)
}

async fn finish(
    conn: &mut sqlx::PgConnection,
    id: Uuid,
    tenant_id: Option<Uuid>,
    outcome: &Processed,
) -> Result<(), Error> {
    let (kind, detail) = outcome.parts();
    sqlx::query!(
        "UPDATE platform.provider_events SET outcome = $2, detail = $3, tenant_id = $4,
             processed_at = now()
         WHERE id = $1",
        id,
        kind,
        detail.chars().take(500).collect::<String>(),
        tenant_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub(crate) struct PaymentReport<'a> {
    pub kind: &'a str,
    pub attempt_id: Uuid,
    /// The provider's own reference of the payment.
    pub payment: &'a str,
    pub amount_minor: i64,
    pub currency: &'a str,
    pub outcome: Outcome,
}

pub(crate) async fn payment_reported(
    tx: &mut TenantTx,
    provider: ProviderKind,
    report: PaymentReport<'_>,
) -> Result<Processed, Error> {
    let PaymentReport {
        kind,
        attempt_id,
        payment,
        amount_minor,
        currency,
        outcome,
    } = report;
    let a = match payments::attempt(tx, attempt_id).await {
        Ok(a) => a,
        Err(Error::NotFound) => return Ok(Processed::Rejected("unknown attempt".into())),
        Err(e) => return Err(e),
    };
    if a.method.provider() != Some(provider) {
        let name = provider.name();
        return Ok(Processed::Rejected(format!("not a {name} attempt")));
    }
    let Some(stored) = a.provider_ref.as_deref() else {
        // The reference is stored right after the provider makes it, before the customer can pay;
        // an event racing that write is retried (the job backs off) instead of being lost.
        return Err(Error::Conflict {
            code: "provider_ref_pending",
            detail: "the attempt does not know its payment at the provider yet".into(),
        });
    };
    if stored != payment {
        return Ok(Processed::Rejected("payment mismatch".into()));
    }
    if !currency.eq_ignore_ascii_case(&a.currency) {
        return Ok(Processed::Rejected("currency mismatch".into()));
    }
    if amount_minor != a.amount_minor {
        return Ok(Processed::Rejected("amount mismatch".into()));
    }
    // Out of order: a failure never regresses a success (A11).
    if outcome == Outcome::Failed && a.status != AttemptStatus::Pending {
        return Ok(Processed::Ignored(
            format!("attempt already {:?}", a.status).to_lowercase(),
        ));
    }
    payments::apply_outcome(tx, attempt_id, outcome, provider.as_str()).await?;
    Ok(Processed::Applied(format!("{kind} → attempt {attempt_id}")))
}

pub(crate) struct RefundReport<'a> {
    /// Our id, unless the refund was made at the provider.
    pub refund_id: Option<Uuid>,
    pub reference: &'a str,
    pub payment: &'a str,
    pub amount_minor: i64,
    pub currency: &'a str,
    pub status: RefundStatus,
    pub made_at: Option<DateTime<Utc>>,
}

/// Our refund moves to the provider's state; a refund made at the provider (its dashboard)
/// enters the ledger. The order's payment state then follows the ledger.
pub(crate) async fn refund_reported(
    tx: &mut TenantTx,
    provider: ProviderKind,
    re: RefundReport<'_>,
) -> Result<Processed, Error> {
    let Some(a) = sqlx::query!(
        "SELECT id, order_id, currency FROM payment_attempts
         WHERE method = ANY($2) AND provider_ref = $1 AND status = 'succeeded'
         ORDER BY created_at DESC LIMIT 1",
        re.payment,
        &provider.methods()
    )
    .fetch_optional(&mut **tx)
    .await?
    else {
        // The payment's success may not be processed yet (events arrive in any order): retry.
        return Err(Error::Conflict {
            code: "payment_pending",
            detail: "no succeeded attempt for the refund yet".into(),
        });
    };
    if !re.currency.eq_ignore_ascii_case(&a.currency) {
        return Ok(Processed::Rejected("currency mismatch".into()));
    }
    let mut order = orders::lock(tx, a.order_id).await?;
    let existing = sqlx::query_scalar!(
        "SELECT id FROM refunds WHERE attempt_id = $3 AND (id = $1 OR provider_ref = $2)",
        re.refund_id,
        re.reference,
        a.id
    )
    .fetch_optional(&mut **tx)
    .await?;
    let detail = match existing {
        Some(id) => {
            // Events arrive in any order: a terminal state never goes back to pending, and the
            // only terminal change is succeeded → failed.
            sqlx::query!(
                "UPDATE refunds SET status = $2, provider_ref = $3, updated_at = now()
                 WHERE id = $1
                   AND (status = 'pending' OR (status = 'succeeded' AND $2 = 'failed'))",
                id,
                re.status.as_str(),
                re.reference
            )
            .execute(&mut **tx)
            .await?;
            format!("refund {id} {:?}", re.status).to_lowercase()
        }
        None => {
            let id = crate::id::new_id();
            sqlx::query!(
                "INSERT INTO refunds (id, tenant_id, order_id, attempt_id, amount_minor, currency,
                     reason, status, provider_ref, created_by, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $10, $7, $8, $11, $9)",
                id,
                tx.tenant_id(),
                a.order_id,
                a.id,
                re.amount_minor,
                a.currency,
                re.status.as_str(),
                re.reference,
                re.made_at.unwrap_or_else(Utc::now),
                format!("made in {}", provider.name()),
                provider.as_str()
            )
            .execute(&mut **tx)
            .await?;
            format!("external refund {} recorded", re.reference)
        }
    };
    payments::settle_refunds(tx, &mut order, provider.as_str()).await?;
    Ok(Processed::Applied(detail))
}
