use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde_json::Value;
use uuid::Uuid;

use super::stripe::{account, apply, refund_status, text};
use crate::orders;
use crate::payments::{self, AttemptStatus, MethodKind, Outcome};

/// Processes one stored provider event (payload `{"id": <provider_events.id>}`).
pub const EVENT_JOB: &str = "payments.provider_event";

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
        "SELECT type, account, livemode, payload, processed_at, outcome, detail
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
    let tenant = match &ev.account {
        Some(a) => {
            sqlx::query_scalar!("SELECT platform.stripe_account_tenant($1)", a)
                .fetch_one(db)
                .await?
        }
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
    let acc = account(&mut tx).await?.ok_or(Error::NotFound)?;
    let outcome = if Some(acc.account_id.as_str()) != ev.account.as_deref() {
        Processed::Rejected("account mismatch".into())
    } else if acc.livemode != ev.livemode {
        Processed::Rejected("livemode mismatch".into())
    } else {
        let object = ev
            .payload
            .pointer("/data/object")
            .cloned()
            .unwrap_or(Value::Null);
        apply(&mut tx, &ev.r#type, &acc, &object).await?
    };
    if let Processed::Rejected(reason) = &outcome {
        tracing::warn!(event = %id, reason, "stripe event rejected");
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

pub(crate) async fn apply_intent(
    tx: &mut TenantTx,
    kind: &str,
    pi: &Value,
) -> Result<Processed, Error> {
    if text(pi, "object") != Some("payment_intent") {
        return Ok(Processed::Rejected("not a payment_intent".into()));
    }
    let Some(attempt_id) = pi
        .pointer("/metadata/attempt_id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<Uuid>().ok())
    else {
        return Ok(Processed::Rejected("no attempt in metadata".into()));
    };
    let a = match payments::attempt(tx, attempt_id).await {
        Ok(a) => a,
        Err(Error::NotFound) => return Ok(Processed::Rejected("unknown attempt".into())),
        Err(e) => return Err(e),
    };
    if a.method != MethodKind::Stripe {
        return Ok(Processed::Rejected("not a Stripe attempt".into()));
    }
    let Some(stored) = a.provider_ref.as_deref() else {
        // The intent id is stored right after Stripe creates it, before the customer can pay;
        // an event racing that write is retried (the job backs off) instead of being lost.
        return Err(Error::Conflict {
            code: "provider_ref_pending",
            detail: "the attempt does not know its payment intent yet".into(),
        });
    };
    if Some(stored) != text(pi, "id") {
        return Ok(Processed::Rejected("payment intent mismatch".into()));
    }
    if !text(pi, "currency").is_some_and(|c| c.eq_ignore_ascii_case(&a.currency)) {
        return Ok(Processed::Rejected("currency mismatch".into()));
    }
    if pi.get("amount").and_then(Value::as_i64) != Some(a.amount_minor) {
        return Ok(Processed::Rejected("amount mismatch".into()));
    }
    let outcome = if kind == "payment_intent.succeeded" {
        if pi
            .get("amount_received")
            .and_then(Value::as_i64)
            .is_some_and(|r| r != a.amount_minor)
        {
            return Ok(Processed::Rejected("amount received mismatch".into()));
        }
        Outcome::Succeeded
    } else {
        // Out of order: a failure never regresses a success (A11).
        if a.status != AttemptStatus::Pending {
            return Ok(Processed::Ignored(
                format!("attempt already {:?}", a.status).to_lowercase(),
            ));
        }
        Outcome::Failed
    };
    payments::apply_outcome(tx, attempt_id, outcome, "stripe").await?;
    Ok(Processed::Applied(format!("{kind} → attempt {attempt_id}")))
}

/// A Stripe refund object (`refund.*` events): our refund by `metadata.refund_id` (or its
/// provider id) moves to Stripe's state; a refund made elsewhere (the Stripe dashboard) enters
/// the ledger. The order's payment state then follows the ledger.
pub(crate) async fn apply_refund_object(tx: &mut TenantTx, re: &Value) -> Result<Processed, Error> {
    if text(re, "object") != Some("refund") {
        return Ok(Processed::Rejected("not a refund".into()));
    }
    let (Some(re_id), Some(pi)) = (text(re, "id"), text(re, "payment_intent")) else {
        return Ok(Processed::Rejected(
            "refund without id or payment intent".into(),
        ));
    };
    let Some(amount) = re.get("amount").and_then(Value::as_i64).filter(|a| *a > 0) else {
        return Ok(Processed::Rejected("refund without amount".into()));
    };
    let status = refund_status(text(re, "status").unwrap_or("pending"));
    let Some(a) = sqlx::query!(
        "SELECT id, order_id, currency FROM payment_attempts
         WHERE method = 'stripe' AND provider_ref = $1 AND status = 'succeeded'
         ORDER BY created_at DESC LIMIT 1",
        pi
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
    if !text(re, "currency").is_some_and(|c| c.eq_ignore_ascii_case(&a.currency)) {
        return Ok(Processed::Rejected("currency mismatch".into()));
    }
    let mut order = orders::lock(tx, a.order_id).await?;
    let ours = re
        .pointer("/metadata/refund_id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<Uuid>().ok());
    let existing = sqlx::query_scalar!(
        "SELECT id FROM refunds WHERE attempt_id = $3 AND (id = $1 OR provider_ref = $2)",
        ours,
        re_id,
        a.id
    )
    .fetch_optional(&mut **tx)
    .await?;
    let detail = match existing {
        Some(id) => {
            // Events arrive in any order: a terminal state never goes back to pending, and the
            // only terminal change Stripe makes is succeeded → failed.
            sqlx::query!(
                "UPDATE refunds SET status = $2, provider_ref = $3, updated_at = now()
                 WHERE id = $1
                   AND (status = 'pending' OR (status = 'succeeded' AND $2 = 'failed'))",
                id,
                match status {
                    payments::RefundStatus::Pending => "pending",
                    payments::RefundStatus::Succeeded => "succeeded",
                    payments::RefundStatus::Failed => "failed",
                },
                re_id
            )
            .execute(&mut **tx)
            .await?;
            format!("refund {id} {status:?}").to_lowercase()
        }
        None => {
            let id = crate::id::new_id();
            let made_at = re
                .get("created")
                .and_then(Value::as_i64)
                .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
                .unwrap_or_else(Utc::now);
            sqlx::query!(
                "INSERT INTO refunds (id, tenant_id, order_id, attempt_id, amount_minor, currency,
                     reason, status, provider_ref, created_by, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, 'made in Stripe', $7, $8, 'stripe', $9)",
                id,
                tx.tenant_id(),
                a.order_id,
                a.id,
                amount,
                a.currency,
                match status {
                    payments::RefundStatus::Pending => "pending",
                    payments::RefundStatus::Succeeded => "succeeded",
                    payments::RefundStatus::Failed => "failed",
                },
                re_id,
                made_at
            )
            .execute(&mut **tx)
            .await?;
            format!("external refund {re_id} recorded")
        }
    };
    payments::settle_refunds(tx, &mut order, "stripe").await?;
    Ok(Processed::Applied(detail))
}
