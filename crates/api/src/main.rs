use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow};
use axum::http::HeaderValue;
use clap::{Parser, Subcommand};
use platform::config::{
    ApiConfig, AppEnv, CheckoutConfig, DbConfig, FulfillmentConfig, GoogleSignInConfig,
    MeiliConfig, OpsConfig, PaymentsConfig, S3Config, ServiceTokenConfig, StaffAuthConfig,
    StorefrontConfig,
};
use platform::storage::Storage;
use sqlx::postgres::PgPoolOptions;

#[derive(Parser)]
#[command(
    name = "api",
    about = "Commerce platform API server and operator commands"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Serve HTTP (default).
    Serve,
    /// Print the OpenAPI document (used by `make openapi`).
    Openapi {
        /// Only the Storefront API (source of the storefront SDK types).
        #[arg(long)]
        storefront: bool,
    },
    /// Apply migrations; run with the owner role's DATABASE_URL.
    Migrate,
    /// Container health probe.
    Healthcheck,
    /// Superadmin operations.
    #[command(subcommand)]
    Admin(api::cli::AdminCommand),
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command.unwrap_or(Command::Serve) {
        Command::Serve => serve().await,
        // No logging here: stdout is the document.
        Command::Openapi { storefront } => {
            let doc = if storefront {
                api::openapi_storefront()
            } else {
                api::openapi()
            };
            println!("{}", doc.to_pretty_json()?);
            Ok(())
        }
        Command::Migrate => migrate().await,
        Command::Healthcheck => healthcheck().await,
        Command::Admin(cmd) => {
            let db = platform::db::pool(&DbConfig::from_env()?)?;
            let result = api::cli::run(&db, cmd).await;
            db.close().await;
            result
        }
    }
}

/// Payment gateways and the pickup-point widget from `CheckoutConfig` and `PaymentsConfig`.
fn checkout_settings(
    c: &CheckoutConfig,
    p: &PaymentsConfig,
    ops: &OpsConfig,
) -> anyhow::Result<commerce::checkout::Settings> {
    let fake = c.payments_fake.then(|| {
        tracing::warn!("PAYMENTS_FAKE=1: the fake payment gateway is enabled (local/e2e only)");
        let secret = c
            .fake_secret
            .clone()
            .map(String::into_bytes)
            .unwrap_or_else(|| commerce::capability::mint().token.into_bytes());
        commerce::payments::FakeGateway::new(secret)
    });
    let packeta = match (&c.packeta_widget_url, &c.packeta_api_key) {
        (Some(url), Some(key)) => Some(commerce::checkout::PacketaWidget {
            script_url: url.to_string(),
            api_key: key.clone(),
        }),
        _ => {
            tracing::warn!("PACKETA_WIDGET_URL/PACKETA_API_KEY not set: no pickup-point widget");
            None
        }
    };
    let stripe = match &p.stripe {
        Some(cfg) => {
            if cfg.mode == platform::config::StripeMode::Simulator {
                tracing::warn!(
                    "no STRIPE_SECRET_KEY: Stripe runs against stripe-mock with the test simulator"
                );
            }
            let http = reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .build()?;
            Some(commerce::payments::stripe::Stripe::new(cfg, http))
        }
        None => {
            tracing::warn!("Stripe is not configured (STRIPE_SECRET_KEY or STRIPE_MOCK_URL)");
            None
        }
    };
    let secrets = ops
        .secrets_key
        .map(|k| Arc::new(platform::crypto::SecretBox::new(&k)));
    if secrets.is_none() {
        tracing::warn!("SECRETS_KEY not set: Fio API tokens cannot be stored");
    }
    Ok(commerce::checkout::Settings {
        payments: commerce::payments::Payments {
            fake,
            stripe,
            tatrapay: Some(commerce::payments::tatrapay::TatraPay::new(
                p.tatrapay_api_url.as_str(),
                p.tatrapay_return_url.as_ref().map(|url| url.as_str()),
            )?),
            gopay: Some(commerce::payments::gopay::GoPay::new(
                p.gopay_api_url.as_str(),
                p.gopay_notify_url.as_ref().map(|url| url.as_str()),
            )?),
            payu: Some(commerce::payments::payu::PayU::new(
                p.payu_api_url.as_str(),
                p.payu_notify_url.as_ref().map(|url| url.as_str()),
            )?),
            paypal: Some(commerce::payments::paypal::PayPal::new(
                p.paypal_api_url.as_str(),
                p.paypal_notify_url.as_ref().map(|url| url.as_str()),
            )?),
            besteron: Some(commerce::payments::besteron::Besteron::new(
                &p.besteron_api_url,
                p.besteron_notify_url.as_ref().map(|url| url.as_str()),
            )?),
            secrets,
        },
        packeta,
    })
}

/// AI helpers from `AiConfig` (Anthropic with a key, else the fake provider; off in prod).
fn ai_helpers() -> anyhow::Result<commerce::ai::Ai> {
    let ai = commerce::ai::Ai::from_config(&platform::config::AiConfig::from_env()?)?;
    match ai.provider() {
        "fake" => tracing::warn!("ANTHROPIC_API_KEY not set: AI helpers use the fake provider"),
        "disabled" => tracing::warn!("ANTHROPIC_API_KEY not set: AI helpers are disabled"),
        _ => tracing::info!(models = ?ai.models, "AI helpers use the Anthropic API"),
    }
    Ok(ai)
}

fn mail_events_from_env(env: AppEnv) -> anyhow::Result<Option<api::MailEvents>> {
    let secret = std::env::var("MAIL_EVENTS_SECRET").ok();
    let topics = std::env::var("MAIL_EVENTS_TOPIC_ARNS").ok();
    mail_events(env, secret.as_deref(), topics.as_deref())
}

fn mail_events(
    env: AppEnv,
    secret: Option<&str>,
    topics: Option<&str>,
) -> anyhow::Result<Option<api::MailEvents>> {
    use commerce::marketing::sns::{SnsVerifier, TopicArn};
    let topics = topics
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| {
            TopicArn::parse(t).with_context(|| {
                format!(
                    "MAIL_EVENTS_TOPIC_ARNS: {t:?} is not an arn:aws:sns:<region>:<account>:<topic>"
                )
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let Some(secret) = secret.filter(|v| !v.trim().is_empty()) else {
        tracing::warn!("MAIL_EVENTS_SECRET not set: bounce/complaint ingestion is off");
        return Ok(None);
    };
    if secret.len() < 32 {
        anyhow::bail!("MAIL_EVENTS_SECRET must be at least 32 characters");
    }
    let secret = api::auth::ServiceToken::new(secret);
    let sns = if topics.is_empty() {
        if env == AppEnv::Prod {
            anyhow::bail!(
                "MAIL_EVENTS_TOPIC_ARNS must name the SES event topics: production accepts only SNS-signed messages"
            );
        }
        tracing::warn!(
            "MAIL_EVENTS_TOPIC_ARNS not set: SES events are accepted unsigned (dev only)"
        );
        None
    } else {
        let http = platform::http::SafeClient::new(Vec::<String>::new())?;
        Some(Arc::new(SnsVerifier::new(topics, http)))
    };
    Ok(Some(api::MailEvents { secret, sns }))
}

fn init_tracing() -> anyhow::Result<()> {
    platform::telemetry::init().map_err(|e| anyhow!(e))
}

/// Webhook secrets + the SSRF-safe client (A21); `None` without `SECRETS_KEY`.
fn webhooks(ops: &OpsConfig, env: AppEnv) -> anyhow::Result<Option<commerce::webhooks::Webhooks>> {
    let Some(key) = ops.secrets_key else {
        tracing::warn!("SECRETS_KEY not set: webhook subscriptions answer 503");
        return Ok(None);
    };
    Ok(Some(commerce::webhooks::Webhooks {
        secrets: platform::crypto::SecretBox::new(&key),
        http: platform::http::SafeClient::from_env()?,
        require_https: env == AppEnv::Prod,
    }))
}

fn google_sign_in(env: AppEnv) -> anyhow::Result<Option<Arc<api::google::GoogleSignIn>>> {
    let Some(cfg) = GoogleSignInConfig::from_env(env)? else {
        tracing::warn!(
            "GOOGLE_CLIENT_ID not set: customers are not offered to sign in with Google"
        );
        return Ok(None);
    };
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    Ok(Some(Arc::new(api::google::GoogleSignIn::new(http, cfg))))
}

const SIGNUPS_PER_HOUR: u32 = 5;

async fn serve() -> anyhow::Result<()> {
    init_tracing()?;
    let cfg = ApiConfig::from_env()?;
    let ops = OpsConfig::from_env()?;
    let auth = StaffAuthConfig::from_env()?;
    let sf = StorefrontConfig::from_env()?;
    let theme_cfg = platform::config::ThemeConfig::from_env()?;
    if theme_cfg.secret.is_none() || theme_cfg.builder_token.is_none() {
        tracing::warn!(
            "THEME_SECRET/THEME_BUILDER_TOKEN not set: theme previews and builds answer 503"
        );
    }
    let db = platform::db::pool(&DbConfig::from_env()?)?;
    let account_domain = sf
        .account_domain
        .clone()
        .ok_or(platform::config::ConfigError::Missing("ACCOUNT_DOMAIN"))?;
    commerce::tenancy::ensure_account_domain(&db, &account_domain)
        .await
        .with_context(|| format!("ACCOUNT_DOMAIN {account_domain}"))?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;
    let auth_service = platform::config::AuthServiceConfig::optional_from_env()?
        .map(|c| api::auth_service::AuthService::new(c.base_url, c.token))
        .transpose()?;
    if auth_service.is_none() {
        tracing::warn!(
            "AUTH_INTERNAL_URL/AUTH_INTERNAL_TOKEN not set: staff invitations answer 503"
        );
    }
    let checkout_cfg = CheckoutConfig::from_env(cfg.env)?;
    let checkout = Arc::new(checkout_settings(
        &checkout_cfg,
        &PaymentsConfig::from_env(cfg.env)?,
        &ops,
    )?);
    let fulfillment = FulfillmentConfig::from_env()?;
    let experiments = sf
        .experiments_secret
        .as_deref()
        .map(|s| commerce::experiments::ExperimentKey::new(s.as_bytes()));
    if experiments.is_none() {
        tracing::warn!("EXPERIMENTS_SECRET not set: nobody is enrolled in A/B experiments");
    }
    let billing = commerce::billing::Billing::new(
        checkout.payments.stripe.as_ref(),
        &platform::config::BillingConfig::from_env()?,
    );
    if billing.is_none() {
        tracing::warn!(
            "Stripe or STRIPE_BILLING_WEBHOOK_SECRET not set: no plans are sold and no trial ends"
        );
    }
    commerce::plans::set_billing_on(billing.is_some());
    let state = api::AppState {
        self_signup: cfg.self_signup.then(|| {
            Arc::new(api::rate_limit::StorefrontLimiter::per_hour(
                SIGNUPS_PER_HOUR,
            ))
        }),
        billing,
        search_console: platform::config::SearchConsoleConfig::from_env(cfg.env)?
            .map(|c| commerce::search_console::SearchConsole::new(&c))
            .transpose()?,
        github: platform::config::GithubConfig::from_env(cfg.env)?
            .map(|c| {
                commerce::themes::github::Github::new(
                    &c,
                    platform::http::SafeClient::from_env()?,
                    &auth.admin_origin,
                )
                .map_err(anyhow::Error::from)
            })
            .transpose()?,
        fetch: platform::http::SafeClient::from_env()?,
        shopify_url: commerce::moving::shopify::admin_url(),
        same_origin_ready: checkout_cfg.same_origin_ready,
        domains: platform::config::DomainConfig::from_env(cfg.env)?,
        google: google_sign_in(cfg.env)?,
        experiments,
        auth_service,
        db: db.clone(),
        http: http.clone(),
        meili: {
            let m = MeiliConfig::search_from_env()?;
            // Short: a slow search degrades to 503 instead of holding storefront requests.
            commerce::search::Meili::new(http.clone(), m.url, m.key, Duration::from_secs(2))
        },
        storage: Storage::s3(&S3Config::from_env()?)?,
        staff_auth: Arc::new(api::auth::StaffAuth::new(http, auth.jwks_url, &auth.issuer)),
        internal_token: api::auth::ServiceToken::new(
            &ServiceTokenConfig::from_env()?.internal_api_token,
        ),
        admin_origin: HeaderValue::from_str(&auth.admin_origin).context("ADMIN_ORIGIN")?,
        public_urls: commerce::storefront::PublicUrls {
            scheme: sf.scheme.clone(),
            port: sf.port,
            account_domain: account_domain.clone(),
        },
        edge: api::edge::EdgePurge::new(sf.edge_purge_url, sf.edge_purge_token),
        webhooks: webhooks(&ops, cfg.env)?,
        secrets: ops
            .secrets_key
            .map(|key| platform::crypto::SecretBox::new(&key)),
        ads: match ops.secrets_key {
            Some(key) => Some(commerce::adtracking::AdTracking::new(
                platform::crypto::SecretBox::new(&key),
                platform::http::SafeClient::from_env()?,
                commerce::adtracking::AdTracking::endpoints_from_env(),
                commerce::storefront::PublicUrls {
                    scheme: sf.scheme,
                    port: sf.port,
                    account_domain,
                },
            )),
            None => None,
        },
        ecomail: ops
            .secrets_key
            .map(|key| {
                let ecomail = platform::config::EcomailConfig::from_env(cfg.env)?;
                anyhow::Ok(commerce::marketing::ecomail::Ecomail::new(
                    &ecomail.api_url,
                    ecomail.notify_url.as_ref(),
                    platform::crypto::SecretBox::new(&key),
                )?)
            })
            .transpose()?,
        rate_limit: Arc::new(api::rate_limit::StorefrontLimiter::new(
            ops.storefront_rate_per_second,
            ops.storefront_rate_burst,
        )),
        coupon_codes: Arc::new(api::rate_limit::StorefrontLimiter::coupon_codes()),
        api_keys: Arc::new(api::rate_limit::StorefrontLimiter::api_keys()),
        store_addresses: Arc::new(api::rate_limit::StorefrontLimiter::store_addresses()),
        carriers: Some(
            commerce::carriers::Carriers::new(
                fulfillment.packeta_api_url.to_string(),
                fulfillment.packeta_validate_url.to_string(),
                fulfillment.ppl_api_url.to_string(),
                fulfillment.gls_api_url.clone(),
                fulfillment.inpost_api_url.clone(),
                fulfillment.dpd_cz_api_url.clone(),
                checkout.payments.secrets.clone(),
            )?
            .with_balikovna(&fulfillment.balikovna_api_url)
            .with_balikovna_points(
                &fulfillment.balikovna_points_url,
                commerce::pickup_points::Timing::balikovna(),
            )
            .with_gls_points(&fulfillment.gls_points_url, Default::default())
            .with_inpost_points(&fulfillment.inpost_points_url)
            .with_dpd_cz_points(
                &fulfillment.dpd_cz_points_url,
                commerce::pickup_points::Timing::dpd_cz(),
            ),
        ),
        vies: commerce::vies::Vies::new(&fulfillment.vies_api_url)?,
        checkout,
        ai: ai_helpers()?,
        mail_events: mail_events_from_env(cfg.env)?,
        themes: theme_cfg
            .secret
            .as_deref()
            .map(|s| commerce::themes::ThemeKeys::new(s.as_bytes())),
        builder_token: theme_cfg
            .builder_token
            .as_deref()
            .map(api::auth::ServiceToken::new),
        theme_builder: match (theme_cfg.builder_url, theme_cfg.builder_token) {
            (Some(url), Some(token)) => Some(commerce::themes::ThemeBuilder {
                url,
                token,
                http: reqwest::Client::new(),
            }),
            _ => None,
        },
    };
    let mut limiters = vec![
        state.rate_limit.clone(),
        state.coupon_codes.clone(),
        state.api_keys.clone(),
        state.store_addresses.clone(),
    ];
    limiters.extend(state.self_signup.clone());
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            limiters.iter().for_each(|l| l.prune());
        }
    });
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    if let Some(bind) = ops.metrics_bind {
        let handle = platform::metrics::install().map_err(|e| anyhow!(e))?;
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            if let Err(e) = platform::metrics::serve(bind, handle, shutdown).await {
                tracing::error!(error = %e, "metrics listener failed");
            }
        });
    }
    let app = api::app(state, cfg.env == AppEnv::Dev);

    let listener = tokio::net::TcpListener::bind(cfg.bind)
        .await
        .with_context(|| format!("bind {}", cfg.bind))?;
    tracing::info!(addr = %cfg.bind, env = ?cfg.env, "api listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            platform::shutdown::signal().await;
            let _ = stop.send(true);
        })
        .await?;
    db.close().await;
    tracing::info!("api stopped");
    Ok(())
}

/// Applies `migrations/` (embedded at build time). Run with the owner role's `DATABASE_URL`.
async fn migrate() -> anyhow::Result<()> {
    init_tracing()?;
    let db = DbConfig::from_env()?;
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(30))
        .connect(&db.url)
        .await
        .context("connect for migrations")?;
    sqlx::migrate!("../../migrations").run(&pool).await?;
    tracing::info!("migrations applied");
    Ok(())
}

/// Container health probe: the runtime image has no shell or curl.
async fn healthcheck() -> anyhow::Result<()> {
    let port = ApiConfig::from_env()?.bind.port();
    reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()?
        .get(format!("http://127.0.0.1:{port}/healthz"))
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

#[cfg(test)]
mod mail_events_tests {
    use super::mail_events;
    use platform::config::AppEnv;

    const SECRET: &str = "local-mail-events-secret-0123456789abcdef";
    const TOPICS: &str =
        "arn:aws:sns:eu-central-1:123456789012:ses-events, arn:aws:sns:eu-west-1:123456789012:ses";

    #[test]
    fn production_needs_topics_to_accept_sns_events() {
        let err = mail_events(AppEnv::Prod, Some(SECRET), None).err().unwrap();
        assert!(err.to_string().contains("MAIL_EVENTS_TOPIC_ARNS"), "{err}");
        let prod = mail_events(AppEnv::Prod, Some(SECRET), Some(TOPICS))
            .unwrap()
            .unwrap();
        assert!(prod.sns.is_some());
        let dev = mail_events(AppEnv::Dev, Some(SECRET), Some(TOPICS))
            .unwrap()
            .unwrap();
        assert!(dev.sns.is_some());
        let unsigned = mail_events(AppEnv::Dev, Some(SECRET), None)
            .unwrap()
            .unwrap();
        assert!(unsigned.sns.is_none());
        assert!(mail_events(AppEnv::Prod, None, None).unwrap().is_none());
    }

    #[test]
    fn malformed_topics_and_short_secrets_refuse_to_boot() {
        let err = mail_events(
            AppEnv::Dev,
            Some(SECRET),
            Some("arn:aws:sns:eu-central-1:1:ses"),
        )
        .err()
        .unwrap();
        assert!(err.to_string().contains("MAIL_EVENTS_TOPIC_ARNS"), "{err}");
        assert!(mail_events(AppEnv::Dev, Some("short"), None).is_err());
    }
}
