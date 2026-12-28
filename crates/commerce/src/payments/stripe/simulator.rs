use chrono::Utc;
use platform::Error;
use serde_json::{Value, json};
use uuid::Uuid;

use super::account::account;
use super::client::Stripe;
use super::events::receive;
use crate::payments::{self, MethodKind, Outcome};

fn simulated(event_id: String, kind: &str, account: &str, object: Value) -> Value {
    json!({
        "id": event_id,
        "object": "event",
        "api_version": "2024-06-20",
        "created": Utc::now().timestamp(),
        "type": kind,
        "livemode": false,
        "account": account,
        "data": { "object": object },
    })
}

async fn deliver(db: &sqlx::PgPool, stripe: &Stripe, event: &Value) -> Result<bool, Error> {
    if !stripe.simulator() {
        return Err(Error::NotFound);
    }
    let raw = serde_json::to_vec(event).map_err(|e| Error::Internal(e.to_string()))?;
    let signature = stripe.sign(&raw, Utc::now())?;
    receive(db, stripe, &signature, &raw).await
}

/// Simulates the customer paying (or failing) an attempt: a Stripe-shaped
/// `payment_intent.succeeded` / `payment_intent.payment_failed` event, signed with the webhook
/// secret and received like a real one. The event id is derived from the attempt and outcome,
/// so pressing the button twice is one event.
pub async fn simulate_payment(
    db: &sqlx::PgPool,
    stripe: &Stripe,
    tenant_id: Uuid,
    attempt_id: Uuid,
    outcome: Outcome,
) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let a = payments::attempt(&mut tx, attempt_id).await?;
    let acc = account(&mut tx).await?.ok_or(Error::NotFound)?;
    tx.commit().await?;
    let pi = a.provider_ref.clone().ok_or_else(|| Error::Conflict {
        code: "attempt_not_initialized",
        detail: "the payment was not started at Stripe yet".into(),
    })?;
    if a.method != MethodKind::Stripe {
        return Err(Error::NotFound);
    }
    let (kind, status, suffix) = match outcome {
        Outcome::Succeeded => ("payment_intent.succeeded", "succeeded", "succeeded"),
        Outcome::Failed => (
            "payment_intent.payment_failed",
            "requires_payment_method",
            "failed",
        ),
    };
    if outcome == Outcome::Succeeded {
        let charge = json!({ "object": "charge", "payment_intent": pi,
            "payment_method_details": { "type": "card" } });
        let id = format!("evt_sim_{}_charge", a.id.simple());
        let event = simulated(id, "charge.succeeded", &acc.account_id, charge);
        deliver(db, stripe, &event).await?;
    }
    let object = json!({
        "id": pi,
        "object": "payment_intent",
        "amount": a.amount_minor,
        "amount_received": if outcome == Outcome::Succeeded { a.amount_minor } else { 0 },
        "currency": a.currency.to_ascii_lowercase(),
        "status": status,
        "livemode": false,
        "metadata": { "attempt_id": a.id, "order_id": a.order_id, "tenant_id": tenant_id },
    });
    let event = simulated(
        format!("evt_sim_{}_{suffix}", a.id.simple()),
        kind,
        &acc.account_id,
        object,
    );
    deliver(db, stripe, &event).await?;
    Ok(())
}

/// Simulates `account.updated`: onboarding completed (`enabled`) or the card_payments
/// capability lost.
pub async fn simulate_account(
    db: &sqlx::PgPool,
    stripe: &Stripe,
    account_id: &str,
    enabled: bool,
) -> Result<(), Error> {
    let state = if enabled { "active" } else { "inactive" };
    let object = json!({
        "id": account_id,
        "object": "account",
        "charges_enabled": enabled,
        "details_submitted": true,
        "capabilities": { "card_payments": state, "blik_payments": state,
                          "p24_payments": state, "transfers": state },
        "requirements": { "disabled_reason": if enabled { Value::Null } else { json!("requirements.past_due") } },
    });
    let event = simulated(
        format!("evt_sim_{}", Uuid::now_v7().simple()),
        "account.updated",
        account_id,
        object,
    );
    deliver(db, stripe, &event).await?;
    Ok(())
}
