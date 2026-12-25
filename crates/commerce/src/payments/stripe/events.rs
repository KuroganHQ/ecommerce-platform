use chrono::Utc;
use platform::Error;
use platform::db::TenantTx;
use serde::Deserialize;
use serde_json::{Value, json};

use super::account::{StripeAccount, account, store_account_state};
use super::client::Stripe;
use crate::audit;
use crate::orders::{self, status::PaymentCommand};
use crate::payments;
use crate::payments::events::{EVENT_JOB, Processed, apply_intent, apply_refund_object};

#[derive(Deserialize)]
struct Envelope {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    account: Option<String>,
    livemode: bool,
}

/// Verifies and stores an event, then enqueues its processing (A11). Returns `false` for a
/// redelivery of an event already stored.
pub async fn receive(
    db: &sqlx::PgPool,
    stripe: &Stripe,
    signature: &str,
    raw: &[u8],
) -> Result<bool, Error> {
    stripe.verify(signature, raw, Utc::now())?;
    let payload: Value = serde_json::from_slice(raw).map_err(|_| Error::Validation {
        code: "invalid_event",
        detail: "the event is not JSON".into(),
    })?;
    let env: Envelope = serde_json::from_value(payload.clone()).map_err(|_| Error::Validation {
        code: "invalid_event",
        detail: "the event has no id, type or livemode".into(),
    })?;
    if env.id.is_empty() || env.id.len() > 255 || env.kind.is_empty() || env.kind.len() > 100 {
        return Err(Error::Validation {
            code: "invalid_event",
            detail: "invalid event id or type".into(),
        });
    }
    let mut tx = db.begin().await?;
    let stored = sqlx::query_scalar!(
        "INSERT INTO platform.provider_events (provider, event_id, type, account, livemode, payload)
         VALUES ('stripe', $1, $2, $3, $4, $5)
         ON CONFLICT (provider, event_id) DO NOTHING
         RETURNING id",
        env.id,
        env.kind,
        env.account.as_deref().map(|a| a.chars().take(255).collect::<String>()),
        env.livemode,
        payload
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

pub(crate) fn text<'a>(v: &'a Value, field: &str) -> Option<&'a str> {
    v.get(field).and_then(Value::as_str)
}

pub(crate) async fn apply(
    tx: &mut TenantTx,
    kind: &str,
    acc: &StripeAccount,
    object: &Value,
) -> Result<Processed, Error> {
    match kind {
        "payment_intent.succeeded"
        | "payment_intent.payment_failed"
        | "payment_intent.canceled" => apply_intent(tx, kind, object).await,
        "charge.refunded" => apply_refund(tx, object).await,
        "refund.created" | "refund.updated" | "refund.failed" | "charge.refund.updated" => {
            apply_refund_object(tx, object).await
        }
        "account.updated" => {
            if text(object, "object") != Some("account")
                || text(object, "id") != Some(acc.account_id.as_str())
            {
                return Ok(Processed::Rejected("account object mismatch".into()));
            }
            let before = acc.ready;
            store_account_state(tx, object).await?;
            let after = account(tx).await?.is_some_and(|a| a.ready);
            if before && !after {
                tracing::warn!(account = %acc.account_id, "stripe capability lost: hidden at checkout");
            }
            audit::record(
                tx,
                "stripe",
                "stripe_account.updated",
                "stripe_account",
                Some(&acc.account_id),
                &json!({ "ready": after, "was_ready": before }),
            )
            .await?;
            Ok(Processed::Applied(format!("account ready: {after}")))
        }
        other => Ok(Processed::Ignored(format!("unhandled type {other}"))),
    }
}

async fn apply_refund(tx: &mut TenantTx, charge: &Value) -> Result<Processed, Error> {
    if text(charge, "object") != Some("charge") {
        return Ok(Processed::Rejected("not a charge".into()));
    }
    let Some(pi) = text(charge, "payment_intent") else {
        return Ok(Processed::Rejected("charge without payment intent".into()));
    };
    let Some(a) = sqlx::query!(
        "SELECT id, order_id, amount_minor, currency FROM payment_attempts
         WHERE method = 'stripe' AND provider_ref = $1 AND status = 'succeeded'
         ORDER BY created_at DESC LIMIT 1",
        pi
    )
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Err(Error::Conflict {
            code: "payment_pending",
            detail: "no succeeded attempt for the charge yet".into(),
        });
    };
    if !text(charge, "currency").is_some_and(|c| c.eq_ignore_ascii_case(&a.currency)) {
        return Ok(Processed::Rejected("currency mismatch".into()));
    }
    let refunded = charge
        .get("amount_refunded")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if refunded <= 0 || refunded > a.amount_minor {
        return Ok(Processed::Rejected("refunded amount out of range".into()));
    }
    let mut order = orders::lock(tx, a.order_id).await?;
    let mut others = payments::refundable(tx, &[a.order_id]).await?;
    others.retain(|p| p.retained);
    if !others.iter().any(|p| p.attempt_id == a.id) {
        return Ok(Processed::Ignored(
            "refund of a duplicate or late payment: the order keeps its payment".into(),
        ));
    }
    others.retain(|p| p.attempt_id != a.id);
    let full = refunded == a.amount_minor && others.iter().all(|p| p.refunded >= p.limit());
    let refunded = refunded + others.iter().map(|p| p.refunded).sum::<i64>();
    let target = if full {
        "refunded"
    } else {
        "partially_refunded"
    };
    if order.payment_status == target && !full {
        // A further partial refund keeps the state; nothing to record.
        return Ok(Processed::Ignored("already partially refunded".into()));
    }
    if order.payment_status == "refunded" {
        return Ok(Processed::Ignored("already refunded".into()));
    }
    orders::apply_payment(tx, &mut order, PaymentCommand::Refund { full }, "stripe").await?;
    platform::queue::publish(
        &mut **tx,
        orders::REFUNDED_EVENT,
        &json!({ "order_id": order.id, "number": order.number.to_string(),
                 "total_minor": order.total_minor, "currency": order.currency,
                 "refunded_minor": refunded, "full": full }),
    )
    .await?;
    Ok(Processed::Applied(format!(
        "refunded {refunded} of {}",
        a.amount_minor + others.iter().map(|p| p.limit()).sum::<i64>()
    )))
}
