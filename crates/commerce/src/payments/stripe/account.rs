use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::Serialize;
use serde_json::{Value, json};
use utoipa::ToSchema;
use uuid::Uuid;

use super::client::Stripe;
use super::hosts::hosts_job;
use super::simulator::simulate_account;
use crate::audit;
use crate::money::Currency;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct StripeAccount {
    pub account_id: String,
    pub livemode: bool,
    pub charges_enabled: bool,
    pub details_submitted: bool,
    /// `active`, `inactive` or `pending`.
    pub card_payments: String,
    /// What Stripe reported for each way to pay, by its names: `blik_payments`: `active`.
    pub capabilities: BTreeMap<String, String>,
    pub disabled_reason: Option<String>,
    /// Stripe is offered at checkout (charges enabled and card payments active).
    pub ready: bool,
    pub updated_at: DateTime<Utc>,
}

impl StripeAccount {
    pub fn ways(&self, currency: Currency) -> Vec<&'static str> {
        let has = |name: &str| self.capabilities.get(name).is_some_and(|s| s == "active");
        let polish = currency == Currency::Pln;
        let mut ways = vec!["card", "apple_pay", "google_pay"];
        ways.extend((polish && has("blik_payments")).then_some("blik"));
        ways.extend((polish && has("p24_payments")).then_some("p24"));
        ways
    }
}

pub async fn account(tx: &mut TenantTx) -> Result<Option<StripeAccount>, Error> {
    Ok(sqlx::query!(
        "SELECT account_id, livemode, charges_enabled, details_submitted, card_payments,
                disabled_reason, updated_at, capabilities
         FROM stripe_accounts"
    )
    .fetch_optional(&mut **tx)
    .await?
    .map(|r| StripeAccount {
        ready: r.charges_enabled && r.card_payments == "active",
        account_id: r.account_id,
        livemode: r.livemode,
        charges_enabled: r.charges_enabled,
        details_submitted: r.details_submitted,
        card_payments: r.card_payments,
        capabilities: serde_json::from_value(r.capabilities).unwrap_or_default(),
        disabled_reason: r.disabled_reason,
        updated_at: r.updated_at,
    }))
}

/// The account's state from a Stripe account object (API response or `account.updated`).
pub(super) async fn store_account_state(tx: &mut TenantTx, object: &Value) -> Result<(), Error> {
    sqlx::query!("SELECT account_id FROM stripe_accounts FOR UPDATE")
        .fetch_optional(&mut **tx)
        .await?;
    let before = account(tx).await?.is_some_and(|a| a.ready);
    let card = object
        .pointer("/capabilities/card_payments")
        .and_then(Value::as_str)
        .filter(|c| matches!(*c, "active" | "inactive" | "pending"))
        .unwrap_or("inactive");
    let reported = object.get("capabilities").and_then(Value::as_object);
    let capabilities: BTreeMap<_, _> = reported
        .into_iter()
        .flatten()
        .filter(|(name, _)| name.ends_with("_payments"))
        .filter_map(|(name, state)| Some((name.as_str(), state.as_str()?)))
        .collect();
    sqlx::query!(
        "UPDATE stripe_accounts SET charges_enabled = $1, details_submitted = $2,
             card_payments = $3, disabled_reason = $4, capabilities = $5, updated_at = now()",
        object
            .get("charges_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        object
            .get("details_submitted")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        card,
        object
            .pointer("/requirements/disabled_reason")
            .and_then(Value::as_str)
            .map(|s| s.chars().take(200).collect::<String>()),
        json!(capabilities)
    )
    .execute(&mut **tx)
    .await?;
    if !before && account(tx).await?.is_some_and(|a| a.ready) {
        let job = hosts_job(tx.tenant_id());
        platform::queue::enqueue(&mut **tx, &job).await?;
    }
    Ok(())
}

/// Starts (or continues) Stripe-hosted onboarding: creates the connected account on first use
/// and returns the onboarding link. In simulator mode the link is `return_url` and the
/// "completed onboarding" arrives as a signed `account.updated` event through [`receive`].
pub async fn start_onboarding(
    db: &sqlx::PgPool,
    stripe: &Stripe,
    tenant_id: Uuid,
    actor: &str,
    return_url: &str,
    refresh_url: &str,
) -> Result<String, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let existing = account(&mut tx).await?;
    let country = sqlx::query_scalar!(
        "SELECT country_codes[1] AS \"country!\" FROM markets ORDER BY is_default DESC, created_at LIMIT 1"
    )
    .fetch_optional(&mut *tx)
    .await?
    .unwrap_or_else(|| "CZ".into());
    tx.commit().await?;
    let account_id = match existing {
        Some(a) => a.account_id,
        None => {
            let id = stripe.create_account(tenant_id, &country).await?;
            if !id.starts_with("acct_") {
                return Err(Error::Unavailable("stripe: unexpected account id".into()));
            }
            let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
            sqlx::query!(
                "INSERT INTO stripe_accounts (tenant_id, account_id, livemode) VALUES ($1, $2, $3)
                 ON CONFLICT (tenant_id) DO NOTHING",
                tenant_id,
                id,
                stripe.livemode()
            )
            .execute(&mut *tx)
            .await?;
            audit::record(
                &mut tx,
                actor,
                "stripe_account.created",
                "stripe_account",
                Some(&id),
                &json!({ "livemode": stripe.livemode() }),
            )
            .await?;
            let stored = account(&mut tx).await?.ok_or(Error::NotFound)?;
            tx.commit().await?;
            stored.account_id
        }
    };
    if stripe.simulator() {
        simulate_account(db, stripe, &account_id, true).await?;
        return Ok(return_url.to_owned());
    }
    stripe
        .account_link(&account_id, refresh_url, return_url)
        .await
}

/// Re-reads the account from Stripe (after the onboarding return). A no-op in simulator mode,
/// where stripe-mock's fixture would overwrite the simulated state.
pub async fn refresh_account(
    db: &sqlx::PgPool,
    stripe: &Stripe,
    tenant_id: Uuid,
) -> Result<Option<StripeAccount>, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let Some(existing) = account(&mut tx).await? else {
        return Ok(None);
    };
    tx.commit().await?;
    if !stripe.simulator() {
        let object = stripe.retrieve_account(&existing.account_id).await?;
        let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
        store_account_state(&mut tx, &object).await?;
        tx.commit().await?;
    }
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let a = account(&mut tx).await?;
    tx.commit().await?;
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polish_methods_are_named_only_in_zloty_and_when_the_account_has_them() {
        let with = |blik: &str, p24: &str| StripeAccount {
            account_id: "acct_1".into(),
            livemode: false,
            charges_enabled: true,
            details_submitted: true,
            card_payments: "active".into(),
            capabilities: [("blik_payments", blik), ("p24_payments", p24)]
                .map(|(name, state)| (name.to_owned(), state.to_owned()))
                .into(),
            disabled_reason: None,
            ready: true,
            updated_at: Utc::now(),
        };
        let cards = ["card", "apple_pay", "google_pay"];
        assert_eq!(with("active", "active").ways(Currency::Czk), cards);
        assert_eq!(with("pending", "inactive").ways(Currency::Pln), cards);
        let all = with("active", "active").ways(Currency::Pln);
        assert_eq!(all, ["card", "apple_pay", "google_pay", "blik", "p24"]);
    }
}
