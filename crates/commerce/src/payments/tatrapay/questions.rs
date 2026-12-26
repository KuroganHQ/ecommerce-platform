//! TatraPay sends no messages, so we ask, at the pace Tatra banka recommends.

use chrono::{DateTime, Duration, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde_json::{Value, json};
use tokio::task::JoinSet;
use uuid::Uuid;

use super::NotTold;
use super::connection::{Answer, Connection};
use super::state::{State, state};
use crate::orders::{self, status::PaymentCommand};
use crate::payments::besteron;
use crate::payments::events::{self, Amount, Message, PaymentReport, Processed, payment_reported};
use crate::payments::gopay;
use crate::payments::paypal::{self, settle::settle};
use crate::payments::provider::{ProviderKind, Start};
use crate::payments::{
    MethodKind, Outcome, Payments, apply_outcome, at_bank, attempt, free_without_money_on_its_way,
    is_final,
};

pub const ASK_JOB: &str = "payments.ask";
pub const ASK_ALL_JOB: &str = "payments.ask_all";
const ASKED_AT_ONCE: usize = 8;
const NEW_PAYMENT_AFTER: Duration = Duration::minutes(15);
const LAST_QUESTION_AFTER: Duration = Duration::hours(24);

pub(crate) fn again_from(chosen_at: DateTime<Utc>) -> DateTime<Utc> {
    chosen_at + NEW_PAYMENT_AFTER
}

fn next_question(started: DateTime<Utc>, chosen_at: Option<DateTime<Utc>>) -> Option<Duration> {
    let now = Utc::now();
    let just_chosen = chosen_at.is_some_and(|at| now - at < Duration::minutes(2));
    match now - started {
        _ if just_chosen => Some(Duration::minutes(1)),
        age if age < Duration::hours(1) => Some(Duration::minutes(5)),
        age if age < Duration::days(1) => Some(Duration::hours(1)),
        age if age < Duration::days(8) => Some(Duration::minutes(288)),
        _ => None,
    }
}

pub(crate) trait Asked {
    const PROVIDER: ProviderKind;
    async fn status(
        &self,
        payment: &str,
        chosen_at: Option<DateTime<Utc>>,
    ) -> Result<Answer, Error>;
    fn message(&self, tenant: Uuid, payment: &str, answer: Answer) -> Message;
}

pub(crate) async fn will_be_asked(db: &sqlx::PgPool, start: &Start) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, start.tenant_id).await?;
    sqlx::query!(
        "UPDATE payment_attempts SET started_from = $2, asked_since = now(),
             ask_at = now() + interval '5 minutes'
         WHERE id = $1 AND status = 'pending' AND provider_ref IS NULL",
        start.attempt_id,
        start.checkout_origin
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn link_must_still_work<B: Asked>(
    db: &sqlx::PgPool,
    tenant: Uuid,
    attempt_id: Uuid,
    bank: &B,
) -> Result<(), Error> {
    match look(db, tenant, attempt_id, bank).await? {
        State::New => Ok(()),
        _ => Err(at_bank()),
    }
}

async fn look<B: Asked>(
    db: &sqlx::PgPool,
    tenant: Uuid,
    attempt_id: Uuid,
    bank: &B,
) -> Result<State, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let a = attempt(&mut tx, attempt_id).await?;
    tx.commit().await?;
    let payment = a.provider_ref;
    let payment = payment.ok_or_else(|| Error::Internal("no payment to ask about".into()))?;
    let answer = bank.status(&payment, a.chosen_at).await?;
    let seen = answer.state;
    if matches!(seen, State::Paid | State::Refused) {
        let message = bank.message(tenant, &payment, answer);
        let word = message.id.clone();
        if !events::store(db, B::PROVIDER, message).await? {
            said_again(db, tenant, B::PROVIDER, &payment, &word).await?;
        }
        return Ok(seen);
    }
    heard(db, tenant, B::PROVIDER, &payment, seen).await?;
    Ok(seen)
}

async fn said_again(
    db: &sqlx::PgPool,
    tenant: Uuid,
    provider: ProviderKind,
    payment: &str,
    word: &str,
) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let first_heard = sqlx::query_scalar!(
        "SELECT received_at FROM platform.provider_events
         WHERE provider = $1 AND event_id = $2 AND processed_at IS NOT NULL",
        provider.as_str(),
        word
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(first_heard) = first_heard {
        over_for_now(&mut tx, provider, payment, first_heard).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// The payment holds nothing any more, and is asked about once more: money may still come.
pub(crate) async fn over_for_now(
    tx: &mut TenantTx,
    provider: ProviderKind,
    payment: &str,
    since: DateTime<Utc>,
) -> Result<(), Error> {
    let last_question = since + LAST_QUESTION_AFTER;
    let order_id = sqlx::query_scalar!(
        "UPDATE payment_attempts SET authorized_at = NULL, ask_at = $3
         WHERE method = $1 AND provider_ref = $2 AND final_at IS NULL AND status <> 'pending'
         RETURNING order_id",
        provider.as_str(),
        payment,
        last_question
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(order_id) = order_id else {
        return Ok(());
    };
    if last_question <= Utc::now() {
        return is_final(tx, provider, payment).await;
    }
    free_without_money_on_its_way(tx, provider, order_id).await
}

pub(crate) async fn heard(
    db: &sqlx::PgPool,
    tenant: Uuid,
    provider: ProviderKind,
    payment: &str,
    seen: State,
) -> Result<(), Error> {
    if matches!(seen, State::Paid | State::Refused) {
        return Ok(());
    }
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let a = sqlx::query!(
        r#"SELECT order_id, coalesce(asked_since, created_at) AS "started!", chosen_at
           FROM payment_attempts WHERE method = $2 AND provider_ref = $1"#,
        payment,
        provider.as_str()
    )
    .fetch_one(&mut *tx)
    .await?;
    let mut order = orders::lock(&mut tx, a.order_id).await?;
    let from = match provider {
        ProviderKind::Besteron => a.started,
        _ => Utc::now(),
    };
    let chosen_at = a.chosen_at.or((seen != State::New).then_some(from));
    let next = next_question(a.started, chosen_at).map(|wait| Utc::now() + wait);
    let known = sqlx::query!(
        r#"UPDATE payment_attempts SET asked_at = now(), chosen_at = coalesce(chosen_at, $2),
               authorized_at = CASE WHEN $3 THEN coalesce(authorized_at, now())
                                    ELSE authorized_at END,
               ask_at = CASE WHEN ask_at IS NOT NULL THEN $4::timestamptz END
           WHERE method = $5 AND provider_ref = $1 AND final_at IS NULL
           RETURNING edit_id, status, $3 AND authorized_at = now() AS "first_authorised!""#,
        payment,
        chosen_at,
        seen == State::Authorised,
        next,
        provider.as_str()
    )
    .fetch_optional(&mut *tx)
    .await?;
    if provider == ProviderKind::Besteron && known.as_ref().is_some_and(|a| a.status != "pending") {
        besteron::connection::let_running_out_be_news_again(&mut tx, payment).await?;
    }
    let first = known.is_some_and(|a| a.first_authorised && a.edit_id.is_none());
    let owes = matches!(order.payment_status.as_str(), "unpaid" | "failed");
    if first && owes && order.status == "pending" {
        let command = PaymentCommand::Authorize;
        orders::apply_payment(&mut tx, &mut order, command, provider.as_str()).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn ask_now(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant: Uuid,
    attempt_id: Uuid,
) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let due = sqlx::query!(
        r#"SELECT coalesce(asked_since, created_at) AS "started!", chosen_at,
                  final_at IS NOT NULL AND NOT EXISTS (
                      SELECT 1 FROM refunds r
                      WHERE r.attempt_id = payment_attempts.id AND r.status = 'pending'
                  ) AS "over!"
           FROM payment_attempts WHERE id = $1 AND ask_at <= now() FOR UPDATE"#,
        attempt_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(due) = due else {
        return Ok(());
    };
    if attempt(&mut tx, attempt_id).await?.method == MethodKind::Paypal {
        sqlx::query!(
            "UPDATE payment_attempts SET asked_at = now() WHERE id = $1",
            attempt_id
        )
        .execute(&mut *tx)
        .await?;
        paypal::settle::plan_next_question(&mut tx, attempt_id, false).await?;
        let paypal = paypal::connection::Connection::open(&mut tx, payments).await?;
        tx.commit().await?;
        if let Some(paypal) = paypal {
            settle(db, &paypal, tenant, attempt_id).await?;
        }
        return Ok(());
    }
    let next = next_question(due.started, due.chosen_at).filter(|_| !due.over);
    let next = next.map(|wait| Utc::now() + wait);
    sqlx::query!(
        "UPDATE payment_attempts SET ask_at = $2, asked_at = now() WHERE id = $1",
        attempt_id,
        next
    )
    .execute(&mut *tx)
    .await?;
    if attempt(&mut tx, attempt_id).await?.method == MethodKind::Besteron {
        let besteron = besteron::connection::Connection::open(&mut tx, payments).await?;
        tx.commit().await?;
        if let Some(besteron) = besteron {
            look(db, tenant, attempt_id, &besteron).await?;
        }
        return Ok(());
    }
    if attempt(&mut tx, attempt_id).await?.method == MethodKind::Gopay {
        let gopay = gopay::connection::Connection::open(&mut tx, payments).await?;
        tx.commit().await?;
        if let Some(gopay) = gopay {
            look(db, tenant, attempt_id, &gopay).await?;
            gopay::refunds::catch_up(db, &gopay, tenant, attempt_id).await?;
        }
        return Ok(());
    }
    let bank = Connection::open(&mut tx, payments).await?;
    tx.commit().await?;
    let Some(bank) = bank else {
        return Ok(());
    };
    look(db, tenant, attempt_id, &bank).await.map(drop)
}

pub async fn ask_due(db: &sqlx::PgPool, payments: &Payments, max: i32) -> Result<usize, Error> {
    let due = sqlx::query!(
        r#"SELECT tenant_id AS "tenant!", attempt_id AS "attempt!"
           FROM platform.due_payment_questions($1)"#,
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
                        "a provider is asked again later");
                }
            });
        }
        match running.join_next().await {
            Some(Err(e)) => tracing::error!(error = %e, "question about a payment"),
            Some(Ok(())) => {}
            None => return Ok(asked),
        }
    }
}

pub async fn came_back(
    db: &sqlx::PgPool,
    provider: ProviderKind,
    payment: &str,
) -> Result<Option<String>, Error> {
    let id = match provider {
        ProviderKind::Gopay => Some(payment.to_owned()).filter(|id| gopay::connection::is_id(id)),
        _ => payment.parse::<Uuid>().ok().map(|id| id.to_string()),
    };
    let Some(payment) = id else {
        return Ok(None);
    };
    let known = if provider == ProviderKind::Besteron {
        let known = sqlx::query!(
            r#"SELECT tenant_id AS "tenant!", attempt_id AS "attempt!"
               FROM platform.besteron_payment($1)"#,
            payment
        );
        let known = known.fetch_optional(db).await?;
        known.map(|k| (k.tenant, k.attempt))
    } else if provider == ProviderKind::Gopay {
        let known = sqlx::query!(
            r#"SELECT tenant_id AS "tenant!", attempt_id AS "attempt!"
               FROM platform.gopay_payment($1)"#,
            payment
        );
        let known = known.fetch_optional(db).await?;
        known.map(|k| (k.tenant, k.attempt))
    } else {
        let known = sqlx::query!(
            r#"SELECT tenant_id AS "tenant!", attempt_id AS "attempt!"
               FROM platform.tatrapay_payment($1)"#,
            payment
        );
        let known = known.fetch_optional(db).await?;
        known.map(|k| (k.tenant, k.attempt))
    };
    let Some((tenant, attempt)) = known else {
        return Ok(None);
    };
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let due = sqlx::query_scalar!(
        r#"UPDATE payment_attempts
           SET ask_at = greatest(now(), asked_at + interval '20 seconds')
           WHERE id = $1
             AND (ask_at > greatest(now(), asked_at + interval '20 seconds')
                  OR (ask_at IS NULL AND $2))
           RETURNING ask_at <= now() AS "due!""#,
        attempt,
        provider == ProviderKind::Gopay
    )
    .fetch_optional(&mut *tx)
    .await?;
    if due == Some(true) {
        let payload = json!({ "attempt_id": attempt });
        let mut job = platform::queue::NewJob::new(ASK_JOB, payload);
        job.tenant_id = Some(tenant);
        platform::queue::enqueue(&mut *tx, &job).await?;
    }
    let shop = sqlx::query_scalar!(
        "SELECT started_from FROM payment_attempts WHERE id = $1",
        attempt
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(shop.map(|shop| format!("{shop}/payment-return?paymentId={payment}")))
}

pub async fn give_up_left(
    db: &sqlx::PgPool,
    payments: &Payments,
    tenant: Uuid,
    order_id: Uuid,
) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let left = sqlx::query!(
        "SELECT id, method, chosen_at FROM payment_attempts
         WHERE order_id = $1 AND method IN ('tatrapay', 'besteron', 'gopay') AND status = 'pending'
           AND provider_ref IS NOT NULL",
        order_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    let bank = Connection::open(&mut tx, payments).await?;
    let besteron = besteron::connection::Connection::open(&mut tx, payments).await?;
    let gopay = gopay::connection::Connection::open(&mut tx, payments).await?;
    tx.commit().await?;
    let Some(left) = left else {
        return Ok(());
    };
    if left.chosen_at.is_none_or(|at| again_from(at) > Utc::now()) {
        return Err(at_bank());
    }
    let gone = || Error::Unavailable("the provider has no account".into());
    let seen = if left.method == ProviderKind::Besteron.as_str() {
        look(db, tenant, left.id, &besteron.ok_or_else(gone)?).await?
    } else if left.method == ProviderKind::Gopay.as_str() {
        look(db, tenant, left.id, &gopay.ok_or_else(gone)?).await?
    } else {
        look(db, tenant, left.id, &bank.ok_or_else(gone)?).await?
    };
    if seen != State::Waiting {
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
        "SELECT id FROM payment_attempts WHERE method = 'tatrapay' AND provider_ref = $1",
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
    let processed = payment_reported(tx, ProviderKind::Tatrapay, report).await?;
    is_final(tx, ProviderKind::Tatrapay, payment).await?;
    Ok(processed)
}
