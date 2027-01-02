//! Outbox dispatcher (spec §13, A14): turns committed events into one job per subscriber.
//! Claiming the events, enqueueing the jobs and setting `dispatched_at` happen in one
//! transaction, so an event is dispatched completely or not at all.

use std::time::Duration;

use chrono::{DateTime, Utc};
use platform::queue::{self, NewJob};
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::watch;

use crate::handlers;

const BATCH: i32 = 100;

/// The job kinds subscribed to an event type. Later WPs add webhooks, emails, analytics and
/// cache purges here. Search jobs are versioned per product (`commerce::search::job_for_event`).
pub fn subscribers(event_type: &str) -> &'static [&'static str] {
    match event_type {
        "inventory.changed" | "price.changed" => &[
            handlers::EVENTS_LOG,
            handlers::EDGE_PURGE,
            handlers::FANOUT_JOB,
            commerce::flows::EVENT_JOB,
        ],
        commerce::orders::CREATED_EVENT => &[
            handlers::EVENTS_LOG,
            handlers::FANOUT_JOB,
            commerce::flows::EVENT_JOB,
            commerce::staff_mail::ORDER_JOB,
        ],
        "cart.changed" => &[handlers::EVENTS_LOG, commerce::flows::EVENT_JOB],
        "order.delivered" => &[handlers::EVENTS_LOG, commerce::flows::EVENT_JOB],
        commerce::staff::INVITED_EVENT => &[handlers::EVENTS_LOG, handlers::STAFF_INVITE_MAIL],
        // Catalog changes both purge the edge and go out as webhooks (product.*, inventory).
        t if commerce::storefront::purge::EVENTS.contains(&t)
            && commerce::webhooks::is_event(t) =>
        {
            &[
                handlers::EVENTS_LOG,
                handlers::EDGE_PURGE,
                handlers::FANOUT_JOB,
            ]
        }
        t if commerce::storefront::purge::EVENTS.contains(&t) => {
            &[handlers::EVENTS_LOG, handlers::EDGE_PURGE]
        }
        // A17: prepaid orders are invoiced on payment, COD orders on dispatch.
        commerce::orders::PAID_EVENT => &[
            handlers::EVENTS_LOG,
            handlers::FANOUT_JOB,
            commerce::invoicing::ISSUE_JOB,
            commerce::staff_mail::ORDER_JOB,
        ],
        commerce::orders::SHIPPED_EVENT => &[
            handlers::EVENTS_LOG,
            handlers::FANOUT_JOB,
            commerce::invoicing::ISSUE_JOB,
        ],
        commerce::customers::EMAIL_VERIFIED_EVENT => {
            &[handlers::EVENTS_LOG, handlers::LINK_GUEST_ORDERS]
        }
        // Refunds also go to the ad platforms that take them (WP20).
        commerce::orders::REFUNDED_EVENT => &[
            handlers::EVENTS_LOG,
            handlers::FANOUT_JOB,
            handlers::AD_REFUND_JOB,
        ],
        // ponytail: a fan-out job per event even for tenants without subscriptions (it finds
        // none and finishes); filter here if event volume makes that noticeable.
        t if commerce::webhooks::is_event(t) => &[handlers::EVENTS_LOG, handlers::FANOUT_JOB],
        _ => &[handlers::EVENTS_LOG],
    }
}

/// What an event of a move still does: the shop's own search, export feeds and cached pages. All
/// of it waits in the move's queue, and one purge serves everything written within the window.
fn moved_jobs(event: &queue::Event, now: DateTime<Utc>) -> Option<NewJob<'static>> {
    const WINDOW: i64 = 10;
    let tenant = event.tenant_id?;
    if !commerce::storefront::purge::EVENTS.contains(&event.event_type.as_str()) {
        return None;
    }
    let slot = now.timestamp().div_euclid(WINDOW);
    let mut job = NewJob::new(
        handlers::EDGE_PURGE,
        json!({ "type": "product.updated", "payload": {} }),
    );
    job.tenant_id = Some(tenant);
    job.queue = commerce::moving::QUEUE;
    job.run_at = DateTime::from_timestamp((slot + 1) * WINDOW, 0);
    job.idempotency_key = Some(format!("moving:{}:{tenant}:{slot}", handlers::EDGE_PURGE));
    Some(job)
}

/// Dispatches one batch; returns the number of events dispatched.
pub async fn dispatch_batch(db: &PgPool) -> Result<usize, sqlx::Error> {
    let mut tx = db.begin().await?;
    let events = queue::claim_outbox(&mut *tx, BATCH).await?;
    // Drawn after the claim: every claimed event's transaction committed before it.
    // It versions the search jobs (spec A27); one job per product and kind per batch.
    let version = commerce::search::next_version(&mut *tx).await?;
    let mut search_jobs = std::collections::HashSet::new();
    let now = chrono::Utc::now();
    for event in &events {
        // Export feeds: one debounced regeneration per tenant and window (idempotency key).
        if let Some(job) =
            commerce::feeds::export::job_for_event(event.tenant_id, &event.event_type, now)
        {
            queue::enqueue(&mut *tx, &job).await?;
        }
        if event.origin.is_some() {
            let search = commerce::search::job_for_event(
                event.tenant_id,
                &event.event_type,
                &event.payload,
                version,
            )
            .filter(|job| search_jobs.insert((job.tenant_id, job.kind, job.payload.to_string())));
            for mut job in search.into_iter().chain(moved_jobs(event, now)) {
                job.queue = commerce::moving::QUEUE;
                queue::enqueue(&mut *tx, &job).await?;
            }
            continue;
        }
        for job in [
            commerce::payments::stripe::job_for_event(event.tenant_id, &event.event_type),
            commerce::ai::review_summary::job_for_event(
                event.tenant_id,
                &event.event_type,
                &event.payload,
                now,
            ),
            commerce::ai::alt_text::job_for_event(
                &mut tx,
                event.tenant_id,
                &event.event_type,
                &event.payload,
                now,
            )
            .await?,
        ]
        .into_iter()
        .flatten()
        {
            queue::enqueue(&mut *tx, &job).await?;
        }
        if let Some(job) = commerce::search::job_for_event(
            event.tenant_id,
            &event.event_type,
            &event.payload,
            version,
        ) && search_jobs.insert((job.tenant_id, job.kind, job.payload.to_string()))
        {
            queue::enqueue(&mut *tx, &job).await?;
        }
        for kind in subscribers(&event.event_type) {
            let mut job = NewJob::new(
                kind,
                json!({
                    "event_id": event.id,
                    "type": event.event_type,
                    "payload": event.payload,
                }),
            );
            job.tenant_id = event.tenant_id;
            job.idempotency_key = Some(format!("outbox:{}:{kind}", event.id));
            queue::enqueue(&mut *tx, &job).await?;
        }
    }
    let ids: Vec<i64> = events.iter().map(|e| e.id).collect();
    queue::mark_dispatched(&mut *tx, &ids).await?;
    tx.commit().await?;
    Ok(events.len())
}

/// Polls until `shutdown`. Polling every 500 ms keeps the dispatch lag under a second
/// (`outbox_lag_seconds` on `/metrics`); ponytail: add LISTEN/NOTIFY wake-ups if that
/// metric shows the lag matters.
pub async fn run(db: PgPool, poll: Duration, mut shutdown: watch::Receiver<bool>) {
    while !*shutdown.borrow() {
        match dispatch_batch(&db).await {
            Ok(n) if n > 0 => continue,
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "outbox dispatch failed"),
        }
        tokio::select! {
            _ = shutdown.changed() => {}
            () = tokio::time::sleep(poll) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webhook_events_fan_out() {
        assert_eq!(
            subscribers("order.created"),
            [
                handlers::EVENTS_LOG,
                handlers::FANOUT_JOB,
                commerce::flows::EVENT_JOB,
                commerce::staff_mail::ORDER_JOB
            ]
        );
        assert!(subscribers("cart.changed").contains(&commerce::flows::EVENT_JOB));
        assert!(subscribers("inventory.changed").contains(&commerce::flows::EVENT_JOB));
        for t in commerce::webhooks::EVENTS {
            assert!(subscribers(t).contains(&handlers::FANOUT_JOB), "{t}");
        }
        assert!(subscribers("product.updated").contains(&handlers::EDGE_PURGE));
        assert_eq!(subscribers("coupon.created"), [handlers::EVENTS_LOG]);
        assert!(subscribers("order.paid").contains(&commerce::staff_mail::ORDER_JOB));
        assert!(subscribers("order.refunded").contains(&handlers::AD_REFUND_JOB));
    }
}
