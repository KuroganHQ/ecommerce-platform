use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use super::connection::{Connection, no, path};
use super::unavailable;
use crate::orders;
use crate::payments::events::{Processed, RefundReport, refund_reported};
use crate::payments::provider::{Payout, ProviderKind, Repay, Sent};
use crate::payments::tatrapay::questions::next_question;
use crate::payments::{AttemptStatus, RefundStatus, attempt};

fn status(refund: &Value) -> RefundStatus {
    match refund["state"].as_str() {
        Some("SUCCESS") => RefundStatus::Succeeded,
        Some("FAILED") => RefundStatus::Failed,
        _ => RefundStatus::Pending,
    }
}

impl Connection {
    /// GoPay takes no number of ours and pays a repeated part twice, so nothing is sent again
    /// for 10 minutes: by then a refund whose answer was lost is in GoPay's list.
    pub async fn refund(&self, db: &sqlx::PgPool, tenant: Uuid, r: &Repay) -> Result<Sent, Error> {
        let mut tx = platform::db::tenant_tx(db, tenant).await?;
        let sends = sqlx::query!(
            "UPDATE refunds r SET sent_at = now() FROM payment_attempts a
             WHERE r.id = $1 AND a.id = r.attempt_id
               AND (r.sent_at IS NULL OR r.sent_at < now() - interval '10 minutes')
             RETURNING a.id AS attempt_id, a.amount_minor",
            r.refund_id
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(paid) = sends else {
            return Ok(Sent::JustAsked);
        };
        plan_questions(&mut tx, paid.attempt_id).await?;
        tx.commit().await?;
        let asked = json!({ "amount": r.amount_minor });
        let to = format!("{}/refunds", path(&r.payment)?);
        let (code, made) = self.call(Method::POST, &to, Some(&asked)).await?;
        match (code, made["id"].as_str()) {
            (201, Some(id)) => Ok(Sent::Accepted(Payout {
                reference: id.to_owned(),
                status: status(&made),
            })),
            (400 | 409, _) => {
                let why = no("no refund", code, &made);
                tracing::warn!(refund = %r.refund_id, %why, "GoPay refuses a refund");
                let whole = r.amount_minor == paid.amount_minor;
                Ok(Sent::No(if whole {
                    "refund_not_there"
                } else {
                    "refund_part_too_early"
                }))
            }
            _ => Err(no("no answer about a refund", code, &made)),
        }
    }

    pub async fn find_refund(
        &self,
        db: &sqlx::PgPool,
        tenant: Uuid,
        r: &Repay,
    ) -> Result<Option<Sent>, Error> {
        self.brings_refunds(db, tenant, &r.payment).await?;
        Ok(None)
    }

    async fn brings_refunds(
        &self,
        db: &sqlx::PgPool,
        tenant: Uuid,
        payment: &str,
    ) -> Result<(), Error> {
        let list = format!("{}/refunds", path(payment)?);
        let (code, said) = self.call(Method::GET, &list, None).await?;
        let (200, Value::Array(mut refunds)) = (code, said) else {
            return Err(unavailable(&format!("no list of refunds, HTTP {code}")));
        };
        refunds.sort_by_key(made_at);
        let mut tx = platform::db::tenant_tx(db, tenant).await?;
        let paid = sqlx::query!(
            "SELECT id, order_id FROM payment_attempts
             WHERE method = 'gopay' AND provider_ref = $1",
            payment
        );
        let paid = paid.fetch_one(&mut *tx).await?;
        orders::lock(&mut tx, paid.order_id).await?;
        for refund in &refunds {
            apply(&mut tx, payment, refund).await?;
        }
        plan_questions(&mut tx, paid.id).await?;
        tx.commit().await?;
        Ok(())
    }
}

/// The questions about a payment that is final: only while a refund at GoPay is open, which GoPay
/// tells nobody about, or while GoPay calls the payment refunded and its list lacks the refunds.
pub(crate) async fn plan_questions(tx: &mut TenantTx, attempt_id: Uuid) -> Result<(), Error> {
    let since = sqlx::query_scalar!(
        "SELECT greatest(
             (SELECT max(sent_at) FROM refunds WHERE attempt_id = a.id AND status = 'pending'),
             (SELECT max(e.received_at) FROM platform.provider_events e
              WHERE e.provider = 'gopay' AND a.status = 'succeeded'
                AND e.event_id IN (a.provider_ref || ':REFUNDED',
                                   a.provider_ref || ':PARTIALLY_REFUNDED')
                AND (SELECT coalesce(sum(amount_minor), 0) FROM refunds
                     WHERE attempt_id = a.id AND provider_ref IS NOT NULL AND status <> 'failed')
                    < CASE e.type WHEN 'payment.refunded' THEN a.amount_minor ELSE 1 END))
         FROM payment_attempts a WHERE a.id = $1",
        attempt_id
    )
    .fetch_one(&mut **tx)
    .await?;
    let next = since.and_then(|since| next_question(since, None));
    sqlx::query!(
        "UPDATE payment_attempts SET asked_since = coalesce($2, asked_since), ask_at = $3
         WHERE id = $1 AND final_at IS NOT NULL",
        attempt_id,
        since,
        next.map(|wait| Utc::now() + wait)
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn made_at(refund: &Value) -> Option<DateTime<Utc>> {
    refund["created_at"].as_str()?.parse().ok()
}

async fn apply(tx: &mut TenantTx, payment: &str, refund: &Value) -> Result<(), Error> {
    let (Some(reference), Some(amount_minor), Some(currency)) = (
        refund["id"].as_str(),
        refund["amount"].as_i64(),
        refund["currency"].as_str(),
    ) else {
        return Err(unavailable("a refund without its ID, amount or currency"));
    };
    let made_at = made_at(refund);
    let report = RefundReport {
        refund_id: ours(tx, payment, reference, amount_minor, made_at).await?,
        reference,
        payment,
        amount_minor,
        currency,
        status: status(refund),
        made_at,
    };
    if let Processed::Rejected(why) = refund_reported(tx, ProviderKind::Gopay, report).await? {
        tracing::error!(
            payment,
            reference,
            why,
            "GoPay lists a refund we did not ask for"
        );
    }
    Ok(())
}

/// The refund of ours that a listed one answers, when its ID is new to us. GoPay's clock may be
/// 5 minutes behind ours; in doubt the refund is ours, so that no money goes out twice.
async fn ours(
    tx: &mut TenantTx,
    payment: &str,
    reference: &str,
    amount_minor: i64,
    made_at: Option<DateTime<Utc>>,
) -> Result<Option<Uuid>, Error> {
    Ok(sqlx::query_scalar!(
        "SELECT r.id FROM refunds r JOIN payment_attempts a ON a.id = r.attempt_id
         WHERE a.method = 'gopay' AND a.provider_ref = $1
           AND r.status = 'pending' AND r.provider_ref IS NULL AND r.amount_minor = $3
           AND r.sent_at - interval '5 minutes' <= coalesce($4, now())
           AND NOT EXISTS (SELECT 1 FROM refunds known
                           WHERE known.attempt_id = a.id AND known.provider_ref = $2)
         ORDER BY r.sent_at LIMIT 1",
        payment,
        reference,
        amount_minor,
        made_at
    )
    .fetch_optional(&mut **tx)
    .await?)
}

/// Brings in the refunds of a paid payment, also those made at GoPay itself.
pub(crate) async fn catch_up(
    db: &sqlx::PgPool,
    gopay: &Connection,
    tenant: Uuid,
    attempt_id: Uuid,
) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let paid = attempt(&mut tx, attempt_id).await?;
    if let Some(payment) = paid.provider_ref
        && paid.status == AttemptStatus::Succeeded
    {
        tx.commit().await?;
        return gopay.brings_refunds(db, tenant, &payment).await;
    }
    plan_questions(&mut tx, attempt_id).await?;
    tx.commit().await?;
    Ok(())
}
