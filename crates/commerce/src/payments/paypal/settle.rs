//! Money moves only when we capture an order the customer agreed to. `capture_asked_at` marks that
//! we asked for it, `final_at` that we never will: an attempt gets only one of them at first.

use platform::Error;
use platform::db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

use super::connection::{Connection, refund_status};
use crate::orders::{self, status::PaymentCommand};
use crate::payments::events::{
    Amount, Message, PaymentReport, Processed, RefundReport, payment_reported, refund_reported,
};
use crate::payments::provider::{Cancel, ProviderKind, Start};
use crate::payments::statements::parse_amount;
use crate::payments::tatrapay::questions::ASK_JOB;
use crate::payments::{Attempt, AttemptStatus, Outcome, attempt, deadline, is_final};
use crate::{capability, order_edits};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seen {
    Open,
    Agreed,
    Paid,
    Refused,
    Waiting,
    Unknown,
}

pub(super) fn is_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub(super) fn amount(told: &Value) -> Option<(i64, &str)> {
    let minor = parse_amount(told["value"].as_str()?).ok()?;
    Some((minor, told["currency_code"].as_str()?))
}

fn captured(order: &Value) -> &Value {
    &order["purchase_units"][0]["payments"]["captures"][0]
}

/// An order says `COMPLETED` also while its capture is `PENDING`, so only the capture counts.
pub(super) fn seen(order: &Value) -> Seen {
    if order.is_null() {
        return Seen::Unknown;
    }
    if order["refused"].is_string() {
        return Seen::Refused;
    }
    match captured(order)["status"].as_str() {
        Some("COMPLETED" | "PARTIALLY_REFUNDED" | "REFUNDED") => Seen::Paid,
        Some("DECLINED" | "FAILED") => Seen::Refused,
        Some(_) => Seen::Waiting,
        None if order["status"] == "APPROVED" => Seen::Agreed,
        None => Seen::Open,
    }
}

pub(super) fn refunds(order: &Value) -> impl Iterator<Item = &Value> {
    let refunds = &order["purchase_units"][0]["payments"]["refunds"];
    refunds.as_array().into_iter().flatten()
}

pub(super) fn number_of(refund: &Value) -> Option<Uuid> {
    refund["custom_id"].as_str()?.parse().ok()
}

pub(super) async fn will_be_asked(db: &sqlx::PgPool, start: &Start) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, start.tenant_id).await?;
    sqlx::query!(
        "UPDATE payment_attempts SET asked_since = now(), ask_at = now() + interval '2 minutes'
         WHERE id = $1 AND status = 'pending' AND provider_ref IS NULL",
        start.attempt_id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn start_over(db: &sqlx::PgPool, start: &Start) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, start.tenant_id).await?;
    let cleared = sqlx::query!(
        "UPDATE payment_attempts SET provider_ref = NULL, payment_link = NULL
         WHERE id = $1 AND status = 'pending' AND capture_asked_at IS NULL AND final_at IS NULL",
        start.attempt_id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if cleared.rows_affected() == 0 {
        return Err(super::unavailable("the order is gone"));
    }
    Ok(())
}

pub(crate) async fn plan_next_question(
    tx: &mut TenantTx,
    attempt_id: Uuid,
    answered: bool,
) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE payment_attempts SET ask_at = CASE
             WHEN final_at IS NOT NULL AND $2 THEN NULL
             WHEN capture_asked_at IS NOT NULL THEN CASE
                 WHEN asked_since > now() - interval '1 hour' THEN now() + interval '5 minutes'
                 WHEN asked_since > now() - interval '1 day' THEN now() + interval '1 hour'
                 WHEN asked_since > now() - interval '8 days' THEN now() + interval '288 minutes'
             END
             WHEN asked_since > now() - interval '10 minutes'
                 THEN asked_since + interval '10 minutes'
             WHEN asked_since > now() - interval '30 minutes'
                 THEN asked_since + interval '30 minutes'
         END
         WHERE id = $1",
        attempt_id,
        answered
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(crate) async fn settle(
    db: &sqlx::PgPool,
    paypal: &Connection,
    tenant: Uuid,
    attempt_id: Uuid,
) -> Result<Seen, Error> {
    let payment = payment_of(db, tenant, attempt_id).await?;
    let mut order = paypal.read(&payment).await?.unwrap_or_default();
    if seen(&order) == Seen::Agreed && may_capture(db, tenant, attempt_id).await? {
        order = paypal.capture(&payment).await?;
    }
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    apply_order(&mut tx, &payment, &order).await?;
    apply_refunds(&mut tx, &payment, &order).await?;
    plan_next_question(&mut tx, attempt_id, true).await?;
    tx.commit().await?;
    Ok(seen(&order))
}

async fn payment_of(db: &sqlx::PgPool, tenant: Uuid, attempt_id: Uuid) -> Result<String, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let payment = attempt(&mut tx, attempt_id).await?.provider_ref;
    tx.commit().await?;
    payment.ok_or_else(|| Error::Internal("no PayPal order to ask about".into()))
}

/// Marks the attempt as asked. A mark younger than a minute belongs to a capture that may still be
/// on its way.
async fn may_capture(db: &sqlx::PgPool, tenant: Uuid, attempt_id: Uuid) -> Result<bool, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let order_id = attempt(&mut tx, attempt_id).await?.order_id;
    let order = orders::lock(&mut tx, order_id).await?;
    let a = attempt(&mut tx, attempt_id).await?;
    let (owed, until) = match a.edit_id {
        None if order.status == "pending" => (order.total_minor, order.payment_expires_at),
        None => return Ok(false),
        Some(edit) => match order_edits::waiting(&mut tx, order_id).await? {
            Some(w) if w.id == edit => (w.difference_minor(), Some(w.expires_at)),
            _ => return Ok(false),
        },
    };
    if a.status != AttemptStatus::Pending || owed != a.amount_minor || order.currency != a.currency
    {
        return Ok(false);
    }
    if let Some(until) = until
        && deadline::last_call(&mut tx, order_id, a.edit_id, until).await? <= chrono::Utc::now()
    {
        return Ok(false);
    }
    let marked = sqlx::query!(
        "UPDATE payment_attempts
         SET capture_asked_at = now(), ask_at = now() + interval '5 minutes',
             asked_since = CASE WHEN capture_asked_at IS NULL THEN now() ELSE asked_since END
         WHERE id = $1 AND final_at IS NULL
           AND (capture_asked_at IS NULL OR capture_asked_at < now() - interval '1 minute')",
        attempt_id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(marked.rows_affected() == 1)
}

/// PayPal has no call that cancels an order. It needs none: without our capture nothing is paid.
pub(crate) async fn cancel(
    db: &sqlx::PgPool,
    paypal: &Connection,
    tenant: Uuid,
    payment: &str,
) -> Result<Cancel, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    sqlx::query!(
        "UPDATE payment_attempts SET final_at = now(), ask_at = NULL
         WHERE method = 'paypal' AND provider_ref = $1 AND capture_asked_at IS NULL
           AND final_at IS NULL",
        payment
    )
    .execute(&mut *tx)
    .await?;
    let closed = sqlx::query_scalar!(
        r#"SELECT final_at IS NOT NULL AS "closed!" FROM payment_attempts
           WHERE method = 'paypal' AND provider_ref = $1"#,
        payment
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    if closed {
        return Ok(Cancel::Cancelled);
    }
    let order = paypal.read(payment).await?.unwrap_or_default();
    if seen(&order) == Seen::Paid {
        return Ok(Cancel::AlreadyPaid {
            success: Message {
                id: payment.to_owned(),
                kind: "order.captured".into(),
                account: Some(tenant.to_string()),
                livemode: paypal.livemode(),
                payload: order,
            },
        });
    }
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    apply_order(&mut tx, payment, &order).await?;
    tx.commit().await?;
    Ok(match seen(&order) {
        Seen::Refused => Cancel::Cancelled,
        _ => Cancel::TooLate,
    })
}

pub(crate) async fn apply(tx: &mut TenantTx, message: &Message) -> Result<Processed, Error> {
    let payment = message.payload["id"].as_str().unwrap_or_default();
    apply_order(tx, payment, &message.payload).await
}

async fn apply_order(tx: &mut TenantTx, payment: &str, order: &Value) -> Result<Processed, Error> {
    let ours = sqlx::query_scalar!(
        "SELECT id FROM payment_attempts WHERE method = 'paypal' AND provider_ref = $1",
        payment
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(attempt_id) = ours else {
        return Ok(Processed::Rejected("not a payment of ours".into()));
    };
    let a = attempt(tx, attempt_id).await?;
    let capture = captured(order);
    if let Some(id) = capture["id"].as_str() {
        sqlx::query!(
            "UPDATE payment_attempts SET capture_id = $2 WHERE id = $1",
            attempt_id,
            id
        )
        .execute(&mut **tx)
        .await?;
    }
    let (outcome, told) = match seen(order) {
        Seen::Paid => (Outcome::Succeeded, amount(&capture["amount"])),
        Seen::Refused => (Outcome::Failed, Some((a.amount_minor, a.currency.as_str()))),
        Seen::Waiting => {
            let why = capture.pointer("/status_details/reason");
            tracing::warn!(attempt = %attempt_id, why = ?why, "PayPal holds a payment");
            is_on_its_way(tx, &a, why).await?;
            return Ok(Processed::Ignored("the capture waits".into()));
        }
        other => return Ok(Processed::Ignored(format!("order is {other:?}"))),
    };
    let (minor, currency) = told.unwrap_or_default();
    let report = PaymentReport {
        kind: "order.captured",
        attempt_id,
        payment,
        amount: Amount::Told { minor, currency },
        outcome,
    };
    let processed = payment_reported(tx, ProviderKind::Paypal, report).await?;
    if let Processed::Rejected(why) = &processed {
        tracing::error!(attempt = %attempt_id, why, "PayPal took money we did not ask for");
    } else {
        is_final(tx, ProviderKind::Paypal, payment).await?;
    }
    Ok(processed)
}

/// PayPal lists every refund of the order, also those made in PayPal itself.
pub(super) async fn apply_refunds(
    tx: &mut TenantTx,
    payment: &str,
    order: &Value,
) -> Result<(), Error> {
    if seen(order) != Seen::Paid {
        return Ok(());
    }
    for refund in refunds(order) {
        let (Some(reference), Some((amount_minor, currency))) =
            (refund["id"].as_str(), amount(&refund["amount"]))
        else {
            continue;
        };
        let made_at = refund["create_time"].as_str();
        let report = RefundReport {
            refund_id: number_of(refund),
            reference,
            payment,
            amount_minor,
            currency,
            status: refund_status(refund),
            made_at: made_at.and_then(|at| at.parse().ok()),
        };
        let applied = refund_reported(tx, ProviderKind::Paypal, report).await?;
        if let Processed::Rejected(why) = applied {
            tracing::error!(
                payment,
                reference,
                why,
                "PayPal lists a refund we did not ask for"
            );
        }
    }
    Ok(())
}

async fn is_on_its_way(tx: &mut TenantTx, a: &Attempt, why: Option<&Value>) -> Result<(), Error> {
    let mut order = orders::lock(tx, a.order_id).await?;
    let first = sqlx::query!(
        "UPDATE payment_attempts SET authorized_at = now(), chosen_at = now()
         WHERE id = $1 AND authorized_at IS NULL AND final_at IS NULL",
        a.id
    )
    .execute(&mut **tx)
    .await?;
    if first.rows_affected() == 1 {
        let data = json!({ "attempt_id": a.id, "reason": why });
        orders::event(tx, a.order_id, "payment_held", &data, "paypal").await?;
    }
    let owes = matches!(order.payment_status.as_str(), "unpaid" | "failed");
    if first.rows_affected() == 1 && a.edit_id.is_none() && owes {
        let command = PaymentCommand::Authorize;
        orders::apply_payment(tx, &mut order, command, "paypal").await?;
    }
    Ok(())
}

/// A message is only a hint: whatever it says, we ask PayPal. Its sender learns nothing.
pub async fn hint(
    db: &sqlx::PgPool,
    tenant: Uuid,
    random: &str,
    message: &[u8],
) -> Result<(), Error> {
    let message: Value = serde_json::from_slice(message).unwrap_or_default();
    let about = &message["resource"];
    let order = about.pointer("/supplementary_data/related_ids/order_id");
    let order = order.or_else(|| about.get("id")).and_then(Value::as_str);
    let Some(order) = order.filter(|id| is_id(id)) else {
        return Ok(());
    };
    let links = about["links"].as_array().into_iter().flatten();
    let up = links.filter(|link| link["rel"] == "up");
    let mut up = up.filter_map(|link| link["href"].as_str()?.rsplit('/').next());
    let capture = up.next().filter(|id| is_id(id));
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let due = sqlx::query!(
        r#"UPDATE payment_attempts SET ask_at =
                   greatest(now(), coalesce(asked_at, '-infinity') + interval '10 seconds'),
               asked_since = CASE WHEN final_at IS NULL THEN asked_since ELSE now() END
           WHERE method = 'paypal'
             AND ((provider_ref = $1 AND final_at IS NULL) OR capture_id = $3)
             AND (ask_at IS NULL OR ask_at >
                  greatest(now(), coalesce(asked_at, '-infinity') + interval '10 seconds'))
             AND EXISTS (SELECT 1 FROM carrier_accounts
                         WHERE carrier = 'paypal' AND hook_hash = $2)
           RETURNING id, ask_at AS "ask_at!""#,
        order,
        capability::hash(random),
        capture
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(due) = due {
        let mut job = platform::queue::NewJob::new(ASK_JOB, json!({ "attempt_id": due.id }));
        job.tenant_id = Some(tenant);
        job.run_at = Some(due.ask_at);
        platform::queue::enqueue(&mut *tx, &job).await?;
    }
    tx.commit().await?;
    Ok(())
}
