use platform::Error;
use platform::db::TenantTx;
use platform::queue::NewJob;
use serde_json::json;
use uuid::Uuid;

use super::account::{account, refresh_account};
use super::client::Stripe;
use crate::storefront::purge::DOMAIN_CHANGED_EVENT;
use crate::tenancy::{self, CheckoutMode};

pub const HOSTS_JOB: &str = "payments.stripe_hosts";
pub const ALL_HOSTS_JOB: &str = "payments.stripe_hosts_all";

pub fn hosts_job(tenant: Uuid) -> NewJob<'static> {
    let mut job = NewJob::new(HOSTS_JOB, json!({}));
    job.tenant_id = Some(tenant);
    job
}

pub fn job_for_event(tenant: Option<Uuid>, event: &str) -> Option<NewJob<'static>> {
    tenant
        .filter(|_| event == DOMAIN_CHANGED_EVENT)
        .map(hosts_job)
}

async fn paying_hosts(tx: &mut TenantTx) -> Result<Vec<String>, Error> {
    let origins = tenancy::checkout_origins(tx).await?.into_iter();
    let hosts = origins.filter_map(|o| {
        let host = o.origin.strip_prefix("https://")?;
        let served = !host.contains(':') && !host.ends_with(".localhost");
        served.then(|| match o.mode {
            CheckoutMode::Isolated => format!("checkout.{host}"),
            CheckoutMode::SameOrigin => host.to_owned(),
        })
    });
    Ok(hosts.collect())
}

/// Apple Pay and Google Pay appear only on hosts registered at the account that is paid.
pub async fn register_hosts(
    db: &sqlx::PgPool,
    stripe: &Stripe,
    tenant: Uuid,
) -> Result<usize, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant).await?;
    let ready = account(&mut tx).await?;
    let ready = ready.filter(|a| a.ready && a.livemode == stripe.livemode());
    let hosts = paying_hosts(&mut tx).await?;
    tx.commit().await?;
    let Some(account) = ready.filter(|_| !stripe.simulator()) else {
        return Ok(0);
    };
    if account.capabilities.is_empty() {
        refresh_account(db, stripe, tenant).await?;
    }
    if hosts.is_empty() {
        return Ok(0);
    }
    let known = stripe.hosts(&account.account_id).await?;
    let (mut added, mut failed) = (0, None);
    for host in &hosts {
        let answer = match known.iter().find(|k| k.name == *host) {
            Some(k) if k.wallets_active || !k.enabled => continue,
            Some(k) => stripe.validate_host(&account.account_id, &k.id).await,
            None => {
                let answer = stripe.add_host(&account.account_id, host).await;
                added += usize::from(answer.is_ok());
                answer
            }
        };
        match answer {
            Ok(taken) if taken.wallets_active => {}
            Ok(_) => tracing::warn!(%tenant, host, "no Apple Pay or Google Pay on this host yet"),
            Err(e) => {
                tracing::warn!(%tenant, host, error = %e, "host not registered at Stripe");
                failed = Some(e);
            }
        }
    }
    failed.map_or(Ok(added), Err)
}
