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
        tx.commit().await?;
        let asked = json!({ "amount": r.amount_minor });
        let to = format!("{}/refunds", path(&r.payment)?);
        let answer = self.call(Method::POST, &to, Some(&asked)).await;
        let is_settled = answer.as_ref().is_ok_and(|(code, made)| {
            matches!(code, 400 | 409) || (*code == 201 && status(made) != RefundStatus::Pending)
        });
        if !is_settled {
            will_be_asked(db, tenant, paid.attempt_id).await?;
        }
        let (code, made) = answer?;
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
        let order = sqlx::query_scalar!(
            "SELECT order_id FROM payment_attempts WHERE method = 'gopay' AND provider_ref = $1",
            payment
        );
        let order = order.fetch_one(&mut *tx).await?;
        orders::lock(&mut tx, order).await?;
        for refund in &refunds {
            apply(&mut tx, payment, refund).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// GoPay tells nobody that a refund failed, so an open one is asked about like a payment.
async fn will_be_asked(db: &sqlx::PgPool, tenant: Uuid, attempt_id: Uuid) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    sqlx::query!(
        "UPDATE payment_attempts SET asked_since = now(), ask_at = now() + interval '5 minutes'
         WHERE id = $1",
        attempt_id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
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
    tx.commit().await?;
    match paid.provider_ref {
        Some(payment) if paid.status == AttemptStatus::Succeeded => {
            gopay.brings_refunds(db, tenant, &payment).await
        }
        _ => Ok(()),
    }
}
