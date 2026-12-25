use chrono::{DateTime, Duration, Utc};
use platform::Error;
use platform::db::TenantTx;
use rand::seq::SliceRandom;
use sqlx::PgPool;
use tokio::task::JoinSet;
use tokio::time::Instant;
use uuid::Uuid;

use super::{OpenPayment, Payments, cancel_payments, open_payments};
use crate::storefront::PublicUrls;
use crate::{checkout, order_edits, orders};

const ASKED_AT_ONCE: usize = 8;
const QUESTIONS_START_FOR: std::time::Duration = std::time::Duration::from_secs(20);

#[derive(Debug, Clone)]
pub(crate) enum Unpaid {
    Order(PublicUrls),
    Change,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Expired,
    ProviderFirst,
    NotNow,
}

/// An order is given up 24 hours after its deadline, but one whose money is on its way not before
/// 7 days after the bank first said so.
pub(crate) async fn last_call(
    tx: &mut TenantTx,
    order_id: Uuid,
    edit_id: Option<Uuid>,
    deadline: DateTime<Utc>,
) -> Result<DateTime<Utc>, Error> {
    let authorised = authorised_at(tx, order_id, edit_id).await?;
    let usual = deadline + Duration::hours(24);
    Ok(authorised.map_or(usual, |at| usual.max(at + Duration::days(7))))
}

async fn authorised_at(
    tx: &mut TenantTx,
    order_id: Uuid,
    edit_id: Option<Uuid>,
) -> Result<Option<DateTime<Utc>>, Error> {
    Ok(sqlx::query_scalar!(
        "SELECT max(authorized_at) FROM payment_attempts
         WHERE order_id = $1 AND edit_id IS NOT DISTINCT FROM $2 AND status = 'pending'",
        order_id,
        edit_id
    )
    .fetch_one(&mut **tx)
    .await?)
}

pub(crate) async fn awaited_payments(
    tx: &mut TenantTx,
    order_id: Uuid,
    edit_id: Option<Uuid>,
    deadline: DateTime<Utc>,
) -> Result<Vec<OpenPayment>, Error> {
    if last_call(tx, order_id, edit_id, deadline).await? <= Utc::now() {
        return Ok(Vec::new());
    }
    open_payments(tx, order_id, edit_id).await
}

/// A10 payment timeouts: cancels unpaid orders and drops unpaid changes whose payment window
/// closed, releasing their stock and coupon. Returns how many expired.
pub async fn expire_due(
    db: &PgPool,
    cfg: &Payments,
    urls: &PublicUrls,
    max: i32,
) -> Result<usize, Error> {
    let last_question = Instant::now() + QUESTIONS_START_FOR;
    let orders = checkout::due_orders(db, max).await;
    let changes = order_edits::due_changes(db, max).await;
    let mut expired = 0;
    let mut questions = Vec::new();
    for (what, due) in [
        (Unpaid::Order(urls.clone()), &orders),
        (Unpaid::Change, &changes),
    ] {
        for &(tenant, order) in due.iter().flatten() {
            match step(db, cfg, &what, tenant, order, false).await {
                Ok(Step::Expired) => expired += 1,
                Ok(Step::ProviderFirst) => questions.push((what.clone(), tenant, order)),
                Ok(Step::NotNow) => {}
                Err(e) => tracing::warn!(%tenant, %order, error = %e, "expiry"),
            }
        }
    }
    questions.shuffle(&mut rand::rng());
    let mut questions = questions.into_iter();
    let mut asked = JoinSet::new();
    loop {
        while asked.len() < ASKED_AT_ONCE
            && Instant::now() < last_question
            && let Some((what, tenant, order)) = questions.next()
        {
            let (db, cfg) = (db.clone(), cfg.clone());
            asked.spawn(async move {
                let step = step(&db, &cfg, &what, tenant, order, true).await;
                step.unwrap_or_else(|e| {
                    tracing::info!(%tenant, %order, answer = %e, "expiry waits for the provider");
                    Step::NotNow
                })
            });
        }
        match asked.join_next().await {
            Some(Ok(step)) => expired += usize::from(step == Step::Expired),
            Some(Err(e)) => tracing::error!(error = %e, "expiry task"),
            None => break,
        }
    }
    orders.and(changes)?;
    Ok(expired)
}

async fn step(
    db: &PgPool,
    cfg: &Payments,
    what: &Unpaid,
    tenant_id: Uuid,
    order_id: Uuid,
    ask: bool,
) -> Result<Step, Error> {
    let mut cancelled: Vec<OpenPayment> = Vec::new();
    loop {
        let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
        let mut order = orders::lock(&mut tx, order_id).await?;
        let change = match what {
            Unpaid::Order(_) => None,
            Unpaid::Change => order_edits::waiting(&mut tx, order_id).await?,
        };
        let (edit_id, deadline) = match (what, &change) {
            (Unpaid::Order(_), _) if order.status == "pending" => (None, order.payment_expires_at),
            (Unpaid::Change, Some(w)) => (Some(w.id), Some(w.expires_at)),
            _ => return Ok(Step::NotNow),
        };
        let Some(deadline) = deadline.filter(|d| *d <= Utc::now()) else {
            return Ok(Step::NotNow);
        };
        let open = awaited_payments(&mut tx, order_id, edit_id, deadline).await?;
        if open.iter().all(|p| cancelled.contains(p)) {
            match (what, change) {
                (Unpaid::Order(urls), _) => checkout::expire(&mut tx, &mut order, urls).await?,
                (Unpaid::Change, Some(w)) => order_edits::expire(&mut tx, order_id, w).await?,
                (Unpaid::Change, None) => return Ok(Step::NotNow),
            }
            tx.commit().await?;
            return Ok(Step::Expired);
        }
        if !ask {
            return Ok(Step::ProviderFirst);
        }
        let last = last_call(&mut tx, order_id, edit_id, deadline).await?;
        if !cancelled.is_empty() || !reserve_next_ask(&mut tx, order_id, last).await? {
            return Ok(Step::NotNow);
        }
        tx.commit().await?;
        cancel_payments(db, cfg, tenant_id, &open).await?;
        cancelled = open;
    }
}

async fn reserve_next_ask(
    tx: &mut TenantTx,
    order_id: Uuid,
    last_call: DateTime<Utc>,
) -> Result<bool, Error> {
    let taken = sqlx::query!(
        "UPDATE orders SET expiry_next_at = least(now() + interval '5 minutes', $2)
         WHERE id = $1 AND (expiry_next_at IS NULL OR expiry_next_at <= now())",
        order_id,
        last_call
    )
    .execute(&mut **tx)
    .await?;
    Ok(taken.rows_affected() == 1)
}
