//! TatraPay sends no messages, so we ask: when the customer comes back, twice more in the next
//! minutes, then at the pace Tatra banka recommends, until its answer is final.

use chrono::{DateTime, Duration, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde_json::{Value, json};
use tokio::task::JoinSet;
use uuid::Uuid;

use super::NotTold;
use super::connection::Connection;
use super::state::{State, state};
use crate::orders::{self, status::PaymentCommand};
use crate::payments::events::{self, Amount, Message, PaymentReport, Processed, payment_reported};
use crate::payments::provider::{ProviderKind, Start};
use crate::payments::{AttemptStatus, Outcome, Payments, apply_outcome, attempt};

pub const ASK_JOB: &str = "payments.tatrapay_ask";
pub const ASK_ALL_JOB: &str = "payments.tatrapay_ask_all";
const ASKED_AT_ONCE: usize = 8;
/// A customer who chose a bank and left may start a new payment after this.
const LEFT_AFTER: Duration = Duration::minutes(15);

pub(crate) fn again_from(chosen_at: DateTime<Utc>) -> DateTime<Utc> {
    chosen_at + LEFT_AFTER
}

pub(super) async fn will_be_asked(db: &sqlx::PgPool, start: &Start) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, start.tenant_id).await?;
    sqlx::query!(
        "UPDATE payment_attempts SET started_from = $2, ask_at = now() + interval '5 minutes'
         WHERE id = $1 AND status = 'pending' AND provider_ref IS NULL",
        start.attempt_id,
        start.checkout_origin
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Asks once and records the answer. `409 payment_at_bank` unless the link still works.
pub(super) async fn ask(
    db: &sqlx::PgPool,
    tenant: Uuid,
    attempt_id: Uuid,
    bank: &Connection,
) -> Result<(), Error> {
    match look(db, tenant, attempt_id, bank).await? {
        State::New => Ok(()),
        _ => Err(at_bank()),
    }
}

fn at_bank() -> Error {
    Error::Conflict {
        code: "payment_at_bank",
        detail: "the bank already has this payment".into(),
    }
}

async fn look(
    db: &sqlx::PgPool,
    tenant: Uuid,
    attempt_id: Uuid,
    bank: &Connection,
) -> Result<State, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let payment = attempt(&mut tx, attempt_id).await?.provider_ref;
    tx.commit().await?;
    let payment = payment.ok_or_else(|| Error::Internal("no payment to ask about".into()))?;
    let answer = bank.status(&payment).await?;
    let seen = answer.state;
    if matches!(seen, State::Paid | State::Refused) {
        let message = bank.message(tenant, &payment, answer);
        events::store(db, ProviderKind::Tatrapay, message).await?;
        return Ok(seen);
    }
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let order_id = attempt(&mut tx, attempt_id).await?.order_id;
    let mut order = orders::lock(&mut tx, order_id).await?;
    let a = attempt(&mut tx, attempt_id).await?;
    let first_authorised = sqlx::query_scalar!(
        r#"UPDATE payment_attempts SET asked_at = now(),
               chosen_at = CASE WHEN $2 THEN coalesce(chosen_at, now()) ELSE chosen_at END,
               authorized_at = CASE WHEN $3 THEN coalesce(authorized_at, now())
                                    ELSE authorized_at END,
               ask_at = CASE WHEN ask_at IS NULL THEN NULL
                   WHEN $2 AND coalesce(chosen_at, now()) > now() - interval '2 minutes'
                       THEN now() + interval '1 minute'
                   WHEN created_at > now() - interval '1 hour' THEN now() + interval '5 minutes'
                   WHEN created_at > now() - interval '1 day' THEN now() + interval '1 hour'
                   WHEN created_at > now() - interval '8 days'
                       THEN now() + interval '288 minutes' END
           WHERE id = $1 RETURNING $3 AND authorized_at = now() AS "first!""#,
        attempt_id,
        seen != State::New,
        seen == State::Authorised
    )
    .fetch_one(&mut *tx)
    .await?;
    let owes = matches!(order.payment_status.as_str(), "unpaid" | "failed");
    let waits = a.status == AttemptStatus::Pending && a.edit_id.is_none();
    if first_authorised && waits && owes {
        let command = PaymentCommand::Authorize;
        orders::apply_payment(&mut tx, &mut order, command, "tatrapay").await?;
    }
    tx.commit().await?;
    Ok(seen)
}

/// The job of one question. Two at the same moment ask once.
pub async fn ask_now(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant: Uuid,
    attempt_id: Uuid,
) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let mine = sqlx::query!(
        "UPDATE payment_attempts SET ask_at = now() + interval '1 minute', asked_at = now()
         WHERE id = $1 AND ask_at <= now()",
        attempt_id
    )
    .execute(&mut *tx)
    .await?;
    let bank = Connection::open(&mut tx, payments).await?;
    tx.commit().await?;
    let Some(bank) = bank.filter(|_| mine.rows_affected() == 1) else {
        return Ok(());
    };
    look(db, tenant, attempt_id, &bank).await.map(drop)
}

pub async fn ask_due(db: &sqlx::PgPool, payments: &Payments, max: i32) -> Result<usize, Error> {
    let due = sqlx::query!(
        r#"SELECT tenant_id AS "tenant!", attempt_id AS "attempt!"
           FROM platform.due_tatrapay_questions($1)"#,
        max
    )
    .fetch_all(db)
    .await?;
    let asked = due.len();
    let mut due = due.into_iter();
    let mut running = JoinSet::new();
    loop {
        while running.len() < ASKED_AT_ONCE
            && let Some(d) = due.next()
        {
            let (db, payments) = (db.clone(), payments.clone());
            running.spawn(async move {
                if let Err(e) = ask_now(&db, &payments, d.tenant, d.attempt).await {
                    tracing::info!(tenant = %d.tenant, attempt = %d.attempt, error = %e,
                        "TatraPay is asked again later");
                }
            });
        }
        match running.join_next().await {
            Some(Err(e)) => tracing::error!(error = %e, "TatraPay question"),
            Some(Ok(())) => {}
            None => return Ok(asked),
        }
    }
}

/// Where the browser goes when the bank sends it back: only to the shop it came from. The payment
/// id proves nothing, it makes us ask sooner, at most every 20 seconds.
pub async fn came_back(db: &sqlx::PgPool, payment: &str) -> Result<Option<String>, Error> {
    let Ok(payment) = payment.parse::<Uuid>() else {
        return Ok(None);
    };
    let known = sqlx::query!(
        r#"SELECT tenant_id AS "tenant!", attempt_id AS "attempt!"
           FROM platform.tatrapay_payment($1)"#,
        payment.to_string()
    )
    .fetch_optional(db)
    .await?;
    let Some(known) = known else {
        return Ok(None);
    };
    let mut tx = platform::db::tenant_tx(db, known.tenant).await?;
    let sooner = sqlx::query!(
        "UPDATE payment_attempts SET ask_at = now()
         WHERE id = $1 AND ask_at IS NOT NULL
           AND (asked_at IS NULL OR asked_at < now() - interval '20 seconds')",
        known.attempt
    )
    .execute(&mut *tx)
    .await?;
    if sooner.rows_affected() == 1 {
        let payload = json!({ "attempt_id": known.attempt });
        let mut job = platform::queue::NewJob::new(ASK_JOB, payload);
        job.tenant_id = Some(known.tenant);
        platform::queue::enqueue(&mut *tx, &job).await?;
    }
    let shop = sqlx::query_scalar!(
        "SELECT started_from FROM payment_attempts WHERE id = $1",
        known.attempt
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(shop.map(|shop| format!("{shop}/payment-return?paymentId={payment}")))
}

/// Before a new payment after a customer left the bank's page: the bank is asked once more, and a
/// payment it has accepted stops the new one.
pub async fn give_up_left(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant: Uuid,
    order_id: Uuid,
) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let left = sqlx::query!(
        "SELECT id, chosen_at FROM payment_attempts
         WHERE order_id = $1 AND method = 'tatrapay' AND status = 'pending'
           AND provider_ref IS NOT NULL",
        order_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    let bank = Connection::open(&mut tx, payments).await?;
    tx.commit().await?;
    let Some(left) = left else {
        return Ok(());
    };
    if left.chosen_at.is_none_or(|at| again_from(at) > Utc::now()) {
        return Err(at_bank());
    }
    let bank = bank.ok_or_else(|| Error::Unavailable("TatraPay has no account".into()))?;
    if look(db, tenant, left.id, &bank).await? != State::Waiting {
        return Err(at_bank());
    }
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    apply_outcome(&mut tx, left.id, Outcome::Failed, "customer").await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn apply(tx: &mut TenantTx, message: &Message) -> Result<Processed, Error> {
    let said = &message.payload;
    let outcome = match state(said) {
        State::Paid => Outcome::Succeeded,
        State::Refused => Outcome::Failed,
        other => return Ok(Processed::Ignored(format!("payment is {other:?}"))),
    };
    let payment = said.get("paymentId").and_then(Value::as_str);
    let payment = payment.unwrap_or_default();
    let ours = sqlx::query_scalar!(
        "UPDATE payment_attempts SET ask_at = NULL
         WHERE method = 'tatrapay' AND provider_ref = $1 RETURNING id",
        payment
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(attempt_id) = ours else {
        return Ok(Processed::Rejected("not a payment of ours".into()));
    };
    let report = PaymentReport {
        kind: &message.kind,
        attempt_id,
        payment,
        amount: Amount::NotTold(NotTold(())),
        outcome,
    };
    payment_reported(tx, ProviderKind::Tatrapay, report).await
}
