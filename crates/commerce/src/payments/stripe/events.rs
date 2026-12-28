use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::account::{account, store_account_state};
use super::client::Stripe;
use super::connection::refund_status;
use crate::audit;
use crate::orders::{self, status::PaymentCommand};
use crate::payments::events::{
    Amount, EVENT_JOB, Message, PaymentReport, Processed, RefundReport, payment_reported,
    refund_reported, store_for,
};
use crate::payments::provider::ProviderKind;
use crate::payments::{self, Outcome};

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
    receive_for(db, stripe, signature, raw, EVENT_JOB).await
}

pub(crate) async fn receive_for(
    db: &sqlx::PgPool,
    stripe: &Stripe,
    signature: &str,
    raw: &[u8],
    job: &'static str,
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
    let message = Message {
        id: env.id,
        kind: env.kind,
        account: env.account,
        livemode: env.livemode,
        payload,
    };
    store_for(db, ProviderKind::Stripe, message, job).await
}

pub(super) fn succeeded(account: &str, intent: Value) -> Message {
    Message {
        id: text(&intent, "id").unwrap_or_default().to_owned(),
        kind: "payment_intent.succeeded".into(),
        account: Some(account.to_owned()),
        livemode: intent.get("livemode") == Some(&Value::Bool(true)),
        payload: json!({ "data": { "object": intent } }),
    }
}

pub(crate) async fn tenant_of(db: &sqlx::PgPool, account: &str) -> Result<Option<Uuid>, Error> {
    let tenant = sqlx::query_scalar!("SELECT platform.stripe_account_tenant($1)", account);
    Ok(tenant.fetch_one(db).await?)
}

fn our_id(v: &Value, pointer: &str) -> Option<Uuid> {
    v.pointer(pointer)?.as_str()?.parse().ok()
}

pub(super) fn text<'a>(v: &'a Value, field: &str) -> Option<&'a str> {
    v.get(field).and_then(Value::as_str)
}

pub(crate) async fn apply(tx: &mut TenantTx, message: &Message) -> Result<Processed, Error> {
    let acc = account(tx).await?.ok_or(Error::NotFound)?;
    if Some(acc.account_id.as_str()) != message.account.as_deref() {
        return Ok(Processed::Rejected("account mismatch".into()));
    }
    if acc.livemode != message.livemode {
        return Ok(Processed::Rejected("livemode mismatch".into()));
    }
    let object = message.payload.pointer("/data/object");
    let object = object.unwrap_or(&Value::Null);
    match message.kind.as_str() {
        "payment_intent.succeeded"
        | "payment_intent.payment_failed"
        | "payment_intent.canceled" => apply_intent(tx, &message.kind, object).await,
        "charge.succeeded" => apply_charge(tx, object).await,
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

async fn apply_intent(tx: &mut TenantTx, kind: &str, pi: &Value) -> Result<Processed, Error> {
    if text(pi, "object") != Some("payment_intent") {
        return Ok(Processed::Rejected("not a payment_intent".into()));
    }
    let Some(attempt_id) = our_id(pi, "/metadata/attempt_id") else {
        return Ok(Processed::Rejected("no attempt in metadata".into()));
    };
    let Some(amount_minor) = pi.get("amount").and_then(Value::as_i64) else {
        return Ok(Processed::Rejected("no amount".into()));
    };
    let outcome = if kind == "payment_intent.succeeded" {
        let received = pi.get("amount_received").and_then(Value::as_i64);
        if received.is_some_and(|r| r != amount_minor) {
            return Ok(Processed::Rejected("amount received mismatch".into()));
        }
        Outcome::Succeeded
    } else {
        Outcome::Failed
    };
    let report = PaymentReport {
        kind,
        attempt_id,
        payment: text(pi, "id").unwrap_or_default(),
        amount: Amount::Told {
            minor: amount_minor,
            currency: text(pi, "currency").unwrap_or_default(),
        },
        outcome,
    };
    payment_reported(tx, ProviderKind::Stripe, report).await
}

fn paid_with(charge: &Value) -> Option<&str> {
    let details = charge.get("payment_method_details")?;
    let wallet = details.pointer("/card/wallet/type");
    let word = wallet.or_else(|| details.get("type"))?.as_str()?;
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
    let named = word.len() <= 40 && word.starts_with(|c: char| c.is_ascii_lowercase());
    (named && word.bytes().all(plain)).then_some(word)
}

async fn apply_charge(tx: &mut TenantTx, charge: &Value) -> Result<Processed, Error> {
    let (Some(payment), Some(word)) = (text(charge, "payment_intent"), paid_with(charge)) else {
        return Ok(Processed::Ignored("no method to name".into()));
    };
    let named = sqlx::query!(
        "UPDATE payment_attempts SET paid_with = $2, updated_at = now()
         WHERE method = 'stripe' AND provider_ref = $1 AND paid_with IS NULL",
        payment,
        word
    )
    .execute(&mut **tx)
    .await?;
    Ok(if named.rows_affected() > 0 {
        Processed::Applied(format!("paid with {word}"))
    } else {
        Processed::Ignored("not our payment, or named already".into())
    })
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

async fn apply_refund_object(tx: &mut TenantTx, re: &Value) -> Result<Processed, Error> {
    if text(re, "object") != Some("refund") {
        return Ok(Processed::Rejected("not a refund".into()));
    }
    let (Some(reference), Some(payment)) = (text(re, "id"), text(re, "payment_intent")) else {
        return Ok(Processed::Rejected(
            "refund without id or payment intent".into(),
        ));
    };
    let Some(amount_minor) = re.get("amount").and_then(Value::as_i64).filter(|a| *a > 0) else {
        return Ok(Processed::Rejected("refund without amount".into()));
    };
    let report = RefundReport {
        refund_id: our_id(re, "/metadata/refund_id"),
        reference,
        payment,
        amount_minor,
        currency: text(re, "currency").unwrap_or_default(),
        status: refund_status(text(re, "status").unwrap_or("pending")),
        made_at: re
            .get("created")
            .and_then(Value::as_i64)
            .and_then(|seconds| DateTime::from_timestamp(seconds, 0)),
    };
    refund_reported(tx, ProviderKind::Stripe, report).await
}
