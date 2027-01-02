use std::time::Duration;

use anyhow::anyhow;
use commerce::themes::ai_edit as themes_ai;
use platform::config::{
    AppEnv, AuthServiceConfig, DbConfig, MeiliConfig, OpsConfig, S3Config, StorefrontConfig,
    WorkerConfig,
};
use platform::mail::{MailConfig, Mailer};
use platform::storage::Storage;
use worker::runner::RunnerConfig;
use worker::{cron, handlers, metrics, outbox, runner};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    platform::telemetry::init().map_err(|e| anyhow!(e))?;
    let cfg = WorkerConfig::from_env()?;
    let db = platform::db::pool(&DbConfig::from_env()?)?;
    let storage = Storage::s3(&S3Config::from_env()?)?;
    let meili = {
        let m = MeiliConfig::admin_from_env()?;
        let http = reqwest::Client::builder().build()?;
        commerce::search::Meili::new(http, m.url, m.key, Duration::from_secs(30))
    };

    // Without MAIL_* the worker still runs every other job; mail jobs wait (retry) until it is
    // configured. A partial MAIL_* setup refuses to start.
    let mailer = MailConfig::optional_from_env()?
        .map(|c| Mailer::new(&c))
        .transpose()?;
    if mailer.is_none() {
        tracing::warn!("MAIL_* is not configured: emails stay queued until it is");
    }
    // Staff invitations need the auth service (sign-in links); other jobs run without it.
    let auth = AuthServiceConfig::optional_from_env()?
        .map(|c| platform::auth_service::AuthService::new(c.base_url, c.token))
        .transpose()?;

    // Webhook deliveries need the secrets key; without it they wait (retry) until it is set.
    let ops = OpsConfig::from_env()?;
    let env: AppEnv = std::env::var("APP_ENV")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(AppEnv::Prod);
    let fetch = platform::http::SafeClient::from_env()?;
    let webhooks = ops.secrets_key.map(|key| commerce::webhooks::Webhooks {
        secrets: platform::crypto::SecretBox::new(&key),
        http: fetch.clone(),
        require_https: env == AppEnv::Prod,
    });
    if webhooks.is_none() {
        tracing::warn!("SECRETS_KEY is not configured: webhook deliveries stay queued until it is");
    }
    // Event partitions exist before the first event of a new month even if the nightly job
    // has not run yet (e.g. after downtime). In the background: startup (and SIGTERM
    // handling) must not wait for a database that is down.
    let partitions_db = db.clone();
    tokio::spawn(async move {
        if let Err(e) = sqlx::query("SELECT platform.ensure_event_partitions(2)")
            .execute(&partitions_db)
            .await
        {
            tracing::warn!(error = %e, "ensuring event partitions failed");
        }
    });
    let upgrades_db = db.clone();
    tokio::spawn(async move {
        match commerce::search::index::queue_settings_upgrades(&upgrades_db).await {
            Ok(0) => {}
            Ok(tenants) => tracing::info!(tenants, "search settings upgrade rebuilds queued"),
            Err(e) => tracing::warn!(error = %e, "queueing search settings upgrades failed"),
        }
    });
    // Edge purges and public URLs (export feeds); the SSRF-safe client for imports and
    // webhooks (A21).
    let sf = StorefrontConfig::from_env()?;
    let urls = commerce::storefront::PublicUrls {
        scheme: sf.scheme,
        port: sf.port,
        account_domain: sf
            .account_domain
            .ok_or(platform::config::ConfigError::Missing("ACCOUNT_DOMAIN"))?,
    };
    // Ad-platform forwarding: fixed vendor hosts through the SSRF-safe client (A21); in dev,
    // AD_PLATFORMS_BASE_URL points them at the mocks.
    let ads = ops.secrets_key.map(|key| {
        commerce::adtracking::AdTracking::new(
            platform::crypto::SecretBox::new(&key),
            fetch.clone(),
            commerce::adtracking::AdTracking::endpoints_from_env(),
            urls.clone(),
        )
    });
    let ecomail_cfg = platform::config::EcomailConfig::from_env(env)?;
    let ecomail = ops
        .secrets_key
        .map(|key| {
            commerce::marketing::ecomail::Ecomail::new(
                &ecomail_cfg.api_url,
                ecomail_cfg.notify_url.as_ref(),
                platform::crypto::SecretBox::new(&key),
            )
        })
        .transpose()?;
    let heureka = ops.secrets_key.map(|key| {
        commerce::heureka::Heureka::new(
            platform::crypto::SecretBox::new(&key),
            fetch.clone(),
            commerce::heureka::Heureka::base_from_env(),
        )
    });
    let admin_origin = std::env::var("ADMIN_ORIGIN").unwrap_or_else(|_| {
        let origin = urls.base("admin.localhost");
        tracing::warn!(%origin, "ADMIN_ORIGIN not set: links in emails to staff use the default");
        origin
    });
    let domains = commerce::domain_checks::Checker::new(
        platform::config::DomainConfig::from_env(env)?,
        fetch.clone(),
    )?;
    let fulfillment = fulfillment(env, &ops)?;
    let admin_origin = admin_origin.trim_end_matches('/').to_owned();
    let extra = handlers::Extra {
        github: platform::config::GithubConfig::from_env(env)?
            .map(|c| commerce::themes::github::Github::new(&c, fetch.clone(), &admin_origin))
            .transpose()?,
        domains: Some(domains),
        edge: platform::edge::EdgePurge::new(sf.edge_purge_url, sf.edge_purge_token),
        fetch,
        shopify_url: commerce::moving::shopify::admin_url(),
        urls,
        ai: commerce::ai::Ai::from_config(&platform::config::AiConfig::from_env()?)?,
        webhooks,
        fio: fio_poller(env, &ops)?,
        theme_builder: theme_builder()?,
        billing: billing(&fulfillment.payments)?,
        search_console: platform::config::SearchConsoleConfig::from_env(env)?
            .map(|c| commerce::search_console::SearchConsole::new(&c))
            .transpose()?,
        fulfillment: Some(fulfillment),
        ads,
        ecomail,
        heureka,
        admin_origin,
    };
    tracing::info!(provider = extra.ai.provider(), "AI helpers");

    let (stop, shutdown) = tokio::sync::watch::channel(false);
    if let Some(bind) = ops.metrics_bind {
        let handle = platform::metrics::install().map_err(|e| anyhow!(e))?;
        tokio::spawn(metrics::refresh(db.clone(), shutdown.clone()));
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            if let Err(e) = platform::metrics::serve(bind, handle, shutdown).await {
                tracing::error!(error = %e, "metrics listener failed");
            }
        });
    }
    tokio::spawn(async move {
        platform::shutdown::signal().await;
        let _ = stop.send(true);
    });

    let host = std::env::var("HOSTNAME").unwrap_or_else(|_| "worker".into());
    let owner = format!("{host}:{}", std::process::id());
    tracing::info!(%owner, concurrency = cfg.concurrency, "worker started");

    let handlers = handlers::all(storage, meili, mailer, auth, extra);
    // WP24: AI theme runs wait minutes for builds of the default queue; their own loops keep
    // them from ever holding the slots those builds need.
    let mut ai_runner = RunnerConfig::new(format!("{owner}/ai"), themes_ai::WORKER_LOOPS);
    ai_runner.queues = vec![themes_ai::QUEUE.into()];
    tokio::join!(
        runner::run_background_jobs(
            db.clone(),
            handlers.clone(),
            RunnerConfig::new(owner, cfg.concurrency),
            shutdown.clone(),
        ),
        runner::run(db.clone(), handlers, ai_runner, shutdown.clone()),
        outbox::run(db.clone(), Duration::from_millis(500), shutdown.clone()),
        cron::run(db.clone(), Duration::from_secs(30), shutdown),
    );

    db.close().await;
    tracing::info!("worker stopped");
    Ok(())
}

/// Carriers (tracking), the ČNB client and the Typst renderer (WP12).
fn fulfillment(
    env: platform::config::AppEnv,
    ops: &platform::config::OpsConfig,
) -> anyhow::Result<handlers::Fulfillment> {
    let c = platform::config::FulfillmentConfig::from_env()?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;
    let payments = platform::config::PaymentsConfig::from_env(env)?;
    let secrets = ops
        .secrets_key
        .map(|k| std::sync::Arc::new(platform::crypto::SecretBox::new(&k)));
    Ok(handlers::Fulfillment {
        carriers: commerce::carriers::Carriers::new(
            c.packeta_api_url.to_string(),
            c.packeta_validate_url.to_string(),
            c.ppl_api_url.to_string(),
            c.gls_api_url.clone(),
            c.inpost_api_url.clone(),
            c.dpd_cz_api_url.clone(),
            secrets.clone(),
        )?
        .with_balikovna(&c.balikovna_api_url),
        payments: commerce::payments::Payments {
            fake: None,
            stripe: payments
                .stripe
                .map(|cfg| commerce::payments::stripe::Stripe::new(&cfg, http.clone())),
            tatrapay: Some(commerce::payments::tatrapay::TatraPay::new(
                payments.tatrapay_api_url.as_str(),
                payments
                    .tatrapay_return_url
                    .as_ref()
                    .map(|url| url.as_str()),
            )?),
            gopay: Some(commerce::payments::gopay::GoPay::new(
                payments.gopay_api_url.as_str(),
                payments.gopay_notify_url.as_ref().map(|url| url.as_str()),
            )?),
            payu: Some(commerce::payments::payu::PayU::new(
                payments.payu_api_url.as_str(),
                payments.payu_notify_url.as_ref().map(|url| url.as_str()),
            )?),
            paypal: Some(commerce::payments::paypal::PayPal::new(
                payments.paypal_api_url.as_str(),
                payments.paypal_notify_url.as_ref().map(|url| url.as_str()),
            )?),
            besteron: Some(commerce::payments::besteron::Besteron::new(
                &payments.besteron_api_url,
                payments
                    .besteron_notify_url
                    .as_ref()
                    .map(|url| url.as_str()),
            )?),
            secrets: secrets.clone(),
        },
        rates: commerce::invoicing::Rates {
            http,
            url: c.cnb_rates_url.to_string(),
            ecb_url: c.ecb_rates_url.to_string(),
        },
        typst: commerce::documents::Typst {
            bin: c.typst_bin.into(),
        },
    })
}

fn billing(
    payments: &commerce::payments::Payments,
) -> anyhow::Result<Option<commerce::billing::Billing>> {
    let billing = commerce::billing::Billing::new(
        payments.stripe.as_ref(),
        &platform::config::BillingConfig::from_env()?,
    );
    commerce::plans::set_billing_on(billing.is_some());
    Ok(billing)
}

/// The Fio API poller when `SECRETS_KEY` is set (stored tokens are encrypted with it).
fn fio_poller(
    env: platform::config::AppEnv,
    ops: &platform::config::OpsConfig,
) -> anyhow::Result<Option<handlers::Fio>> {
    let p = platform::config::PaymentsConfig::from_env(env)?;
    let Some(key) = ops.secrets_key else {
        tracing::warn!("SECRETS_KEY not set: Fio API polling is off");
        return Ok(None);
    };
    Ok(Some(handlers::Fio {
        secrets: std::sync::Arc::new(platform::crypto::SecretBox::new(&key)),
        base_url: p.fio_api_url.to_string(),
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()?,
    }))
}

/// The theme builder (WP23) when both its URL and token are configured.
fn theme_builder() -> anyhow::Result<Option<handlers::ThemeBuilder>> {
    let cfg = platform::config::ThemeConfig::from_env()?;
    Ok(match (cfg.builder_url, cfg.builder_token) {
        (Some(url), Some(token)) => Some(handlers::ThemeBuilder {
            url,
            token,
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .build()?,
        }),
        _ => {
            tracing::warn!("THEME_BUILDER_URL/THEME_BUILDER_TOKEN not set: theme builds wait");
            None
        }
    })
}
