//! Superadmin commands (`api admin ...`, spec §5, A29). Run inside the api container, which
//! has the runtime database URL and the auth service's internal token:
//! `make admin args="create-tenant --slug demo --name Demo --owner-email owner@example.com"`.

use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, bail};
use clap::Subcommand;
use commerce::domain_checks::{self, Checker};
use commerce::tenancy::{self, CreatedTenant, NewTenant};
use commerce::themes::{self, ArtifactKind};
use platform::config::{AppEnv, DomainConfig, LOCAL_SHOP_DOMAIN, S3Config, StorefrontConfig};
use platform::http::SafeClient;
use platform::storage::Storage;
use serde_json::json;
use sqlx::PgPool;

#[derive(Debug, Subcommand)]
pub enum AdminCommand {
    /// Create a tenant with a default CZ market, the `<slug>.<SHOP_DOMAIN>` domain and an owner
    /// (created in the auth service if new, then invited by magic link).
    CreateTenant {
        #[arg(long)]
        slug: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        owner_email: String,
    },
    /// Add a domain to a tenant's market. Non-`.localhost` domains stay unverified until
    /// `verify-domain` finds the TXT record.
    AddDomain {
        /// Tenant slug.
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        host: String,
        /// Market code; the default market when omitted.
        #[arg(long)]
        market: Option<String>,
        /// Make it the market's primary domain (`.localhost` only: any other must work first).
        #[arg(long)]
        primary: bool,
    },
    /// Check the domain's verification TXT record and give the domain to the tenant whose value
    /// it holds.
    VerifyDomain {
        #[arg(long)]
        host: String,
    },
    /// Create or complete the demo shop (tenant `demo`, CZ + SK markets, 60 products, a sale,
    /// a coupon). Idempotent.
    SeedDemo {
        #[arg(long, default_value = "owner@lnen.example")]
        owner_email: String,
    },
    /// Add an address to a tenant's email suppression list (§11.4, A29): nothing is sent to it
    /// any more (`complaint` stops marketing mail only).
    SuppressEmail {
        /// Tenant slug.
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        email: String,
        /// `manual` (default), `bounce` or `complaint`.
        #[arg(long, default_value = "manual")]
        reason: String,
        #[arg(long)]
        note: Option<String>,
    },
    /// Create or update the plans of `commerce::plans` at Stripe: products, prices and the
    /// customer portal. Safe to run twice. Run it once per Stripe account and after every change
    /// of a price.
    SyncPlans {
        /// Only where the local mock plays Stripe; does nothing with a real account or without one.
        #[arg(long)]
        stand_in_only: bool,
    },
    /// Override the monthly AI token allowance of a shop without a plan (spec §12.1); without
    /// `--tokens` the override is removed and the default (AI_PLAN_QUOTAS) applies again.
    SetAiQuota {
        /// Tenant slug.
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        tokens: Option<i64>,
    },
    /// Upload packed artifacts (`theme-kit pack` output under `--root`) to the private bucket,
    /// register them, publish the theme as the default for every tenant following it and set
    /// the checkout artifact (spec A22, A30). Then purges the edge.
    PublishArtifacts {
        #[arg(long)]
        root: PathBuf,
        /// Theme artifact id to publish as the default theme.
        #[arg(long)]
        theme: Option<String>,
        /// Checkout artifact id.
        #[arg(long)]
        checkout: Option<String>,
        /// The default theme's source archive (`.tar.gz`, WP23): stored with the theme
        /// artifact so tenants can fork it and reset to it.
        #[arg(long, requires = "theme")]
        theme_source: Option<PathBuf>,
    },
    /// Queue a full search rebuild (index swap) for every tenant, or one (`--tenant <slug>`),
    /// e.g. after a restore (Meilisearch is not backed up; A27, A29).
    Reindex {
        #[arg(long)]
        tenant: Option<String>,
    },
    /// List dead jobs (newest first; spec §13).
    DeadJobs {
        #[arg(long)]
        kind: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: i32,
    },
    /// Put a dead job back in the queue with fresh attempts.
    RequeueJob {
        #[arg(long)]
        id: i64,
    },
}

/// Settings only the CLI needs (read when a command runs).
struct CliEnv {
    auth: platform::config::AuthServiceConfig,
    admin_url: String,
}

fn domain_config() -> anyhow::Result<DomainConfig> {
    let env = std::env::var("APP_ENV")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(AppEnv::Prod);
    Ok(DomainConfig::from_env(env)?)
}

impl CliEnv {
    fn load() -> anyhow::Result<Self> {
        Ok(Self {
            auth: platform::config::AuthServiceConfig::from_env()?,
            admin_url: std::env::var("ADMIN_ORIGIN").context("ADMIN_ORIGIN is not set")?,
        })
    }
}

pub async fn run(db: &PgPool, cmd: AdminCommand) -> anyhow::Result<()> {
    if let AdminCommand::PublishArtifacts {
        root,
        theme,
        checkout,
        theme_source,
    } = &cmd
    {
        return publish_artifacts(
            db,
            root,
            theme.as_deref(),
            checkout.as_deref(),
            theme_source.as_deref(),
        )
        .await;
    }
    if let AdminCommand::SuppressEmail {
        tenant,
        email,
        reason,
        note,
    } = &cmd
    {
        return suppress_email(db, tenant, email, reason, note.as_deref()).await;
    }
    if let AdminCommand::SetAiQuota { tenant, tokens } = &cmd {
        return set_ai_quota(db, tenant, *tokens).await;
    }
    if let AdminCommand::SyncPlans { stand_in_only } = &cmd {
        return sync_plans(*stand_in_only).await;
    }
    match &cmd {
        AdminCommand::Reindex { tenant } => return reindex(db, tenant.as_deref()).await,
        AdminCommand::DeadJobs { kind, limit } => {
            let jobs =
                platform::queue::list(db, Some("dead"), kind.as_deref(), None, *limit).await?;
            return print_json(&serde_json::to_value(jobs)?);
        }
        AdminCommand::RequeueJob { id } => {
            if !platform::queue::requeue(db, *id).await? {
                bail!("job {id} is not dead");
            }
            return print_json(&json!({ "requeued": id }));
        }
        _ => {}
    }
    let env = CliEnv::load()?;
    match cmd {
        AdminCommand::CreateTenant {
            slug,
            name,
            owner_email,
        } => {
            let shop_domain = domain_config()?.shop_domain;
            let created = create_tenant(db, &env, &slug, &name, &owner_email, &shop_domain).await?;
            print_json(&json!({
                "tenant_id": created.tenant_id,
                "market_id": created.market_id,
                "hostname": created.hostname,
                "invited": owner_email,
            }))
        }
        AdminCommand::SeedDemo { owner_email } => seed_demo(db, &env, &owner_email).await,
        AdminCommand::PublishArtifacts { .. }
        | AdminCommand::SuppressEmail { .. }
        | AdminCommand::Reindex { .. }
        | AdminCommand::DeadJobs { .. }
        | AdminCommand::RequeueJob { .. }
        | AdminCommand::SetAiQuota { .. }
        | AdminCommand::SyncPlans { .. } => Ok(()),
        AdminCommand::AddDomain {
            tenant,
            host,
            market,
            primary,
        } => {
            domain_checks::ensure_connectable(&domain_config()?, &host)?;
            let d = tenancy::add_domain(db, &tenant, &host, market.as_deref(), primary).await?;
            print_json(&json!({
                "hostname": d.hostname,
                "verified": d.verified,
                "txt_record": (!d.verified).then(|| json!({ "name": d.txt_name(), "value": d.txt_value() })),
            }))
        }
        AdminCommand::VerifyDomain { host } => {
            let host = tenancy::normalize_host(&host)?;
            let name = tenancy::txt_name(&host);
            let checker = Checker::new(domain_config()?, SafeClient::from_env()?)?;
            let verified = tenancy::verify_domain(db, &host, &checker.txt(&name).await?).await?;
            print_json(&json!({ "hostname": host, "verified": verified }))?;
            if !verified {
                bail!("TXT record {name} does not hold the value add-domain printed");
            }
            Ok(())
        }
    }
}

async fn create_tenant(
    db: &PgPool,
    env: &CliEnv,
    slug: &str,
    name: &str,
    owner_email: &str,
    shop_domain: &str,
) -> anyhow::Result<CreatedTenant> {
    // Fail on a bad slug before touching the auth service.
    tenancy::validate_slug(slug)?;
    // 1. Find or create the owner in the auth service (idempotent), without emailing yet.
    let auth =
        crate::auth_service::AuthService::new(env.auth.base_url.clone(), env.auth.token.clone())?;
    let user_id = auth.ensure_user(owner_email, name).await?;
    // 2. Tenant, market, domain, membership, audit entry and event in one transaction.
    let created = tenancy::create_tenant(
        db,
        &NewTenant {
            slug,
            name,
            owner_user_id: &user_id,
            owner_email,
            signup_user_id: None,
            home: &commerce::markets::CZECHIA,
            shop_domain,
            moving_from: None,
            trial: false,
        },
    )
    .await?;
    // 3. Only now send the magic link invitation.
    auth.invite(owner_email, &env.admin_url)
        .await
        .context("tenant created, but sending the invitation failed; rerun the invite")?;
    Ok(created)
}

async fn suppress_email(
    db: &PgPool,
    tenant: &str,
    email: &str,
    reason: &str,
    note: Option<&str>,
) -> anyhow::Result<()> {
    use commerce::notifications::{self, SuppressionReason};
    let reason = match reason {
        "manual" => SuppressionReason::Manual,
        "bounce" => SuppressionReason::Bounce,
        "complaint" => SuppressionReason::Complaint,
        other => bail!("unknown reason {other:?} (manual, bounce, complaint)"),
    };
    let tenant_id = sqlx::query_scalar!("SELECT id FROM platform.tenants WHERE slug = $1", tenant)
        .fetch_optional(db)
        .await?
        .with_context(|| format!("no tenant {tenant:?}"))?;
    let email = commerce::staff::normalize_email(email)?;
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    notifications::suppress(&mut tx, &email, reason, note).await?;
    let reason = sqlx::query_scalar!(
        "SELECT reason FROM email_suppressions WHERE email = lower(btrim($1))",
        email
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    print_json(&json!({ "tenant": tenant, "suppressed": email, "reason": reason }))
}

async fn sync_plans(stand_in_only: bool) -> anyhow::Result<()> {
    use platform::config::{ApiConfig, BillingConfig, PaymentsConfig};
    let stripe = PaymentsConfig::from_env(ApiConfig::from_env()?.env)?
        .stripe
        .map(|cfg| commerce::payments::stripe::Stripe::new(&cfg, reqwest::Client::new()));
    let billing = commerce::billing::Billing::new(stripe.as_ref(), &BillingConfig::from_env()?);
    if stand_in_only && !billing.as_ref().is_some_and(|b| b.is_stand_in()) {
        return print_json(&json!({ "skipped": "the local mock does not play Stripe here" }));
    }
    let billing =
        billing.context("STRIPE_SECRET_KEY and STRIPE_BILLING_WEBHOOK_SECRET must be set")?;
    print_json(&json!({ "changed": billing.sync_plans().await? }))
}

async fn set_ai_quota(db: &PgPool, tenant: &str, tokens: Option<i64>) -> anyhow::Result<()> {
    if tokens.is_some_and(|t| t < 0) {
        bail!("--tokens must be 0 or more");
    }
    let tenant_id = sqlx::query_scalar!(
        "UPDATE platform.tenants SET ai_monthly_tokens = $2
         WHERE slug = $1 AND plan = 'standard' RETURNING id",
        tenant,
        tokens
    )
    .fetch_optional(db)
    .await?
    .with_context(|| format!("no tenant {tenant:?} without a plan"))?;
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    commerce::audit::record(
        &mut tx,
        commerce::audit::PLATFORM_ACTOR,
        "ai.quota.set",
        "tenant",
        Some(&tenant_id.to_string()),
        &json!({ "ai_monthly_tokens": tokens }),
    )
    .await?;
    tx.commit().await?;
    print_json(&json!({ "tenant": tenant, "ai_monthly_tokens": tokens }))
}

async fn seed_demo(db: &PgPool, env: &CliEnv, owner_email: &str) -> anyhow::Result<()> {
    let existing = sqlx::query_scalar!(
        "SELECT id FROM platform.tenants WHERE slug = $1",
        crate::seed::TENANT
    )
    .fetch_optional(db)
    .await?;
    let tenant_id = match existing {
        Some(id) => id,
        None => {
            let (slug, name) = (crate::seed::TENANT, "Lnen & Co.");
            create_tenant(db, env, slug, name, owner_email, LOCAL_SHOP_DOMAIN)
                .await?
                .tenant_id
        }
    };
    let storage = Storage::s3(&S3Config::from_env()?)?;
    let summary = crate::seed::Seeder {
        db,
        storage: &storage,
    }
    .run(tenant_id)
    .await?;
    edge_purge()?.tenant(tenant_id).await;
    if let Ok(address) = std::env::var("SAMPLE_APP_URL") {
        let slug = crate::seed::SAMPLE_APP_HOME;
        let home = sqlx::query_scalar!("SELECT id FROM platform.tenants WHERE slug = $1", slug)
            .fetch_optional(db)
            .await?;
        let home = match home {
            Some(id) => id,
            None => {
                let owner = "developer@order-notes.example";
                create_tenant(db, env, slug, "Order notes", owner, LOCAL_SHOP_DOMAIN)
                    .await?
                    .tenant_id
            }
        };
        crate::seed::sample_app(db, home, &address).await?;
    }
    print_json(&json!({
        "tenant_id": summary.tenant_id,
        "products_created": summary.products_created,
        "images_created": summary.images_created,
        "shops": ["demo.localhost", "demo-sk.localhost"],
        "owner": owner_email,
    }))
}

fn edge_purge() -> anyhow::Result<crate::edge::EdgePurge> {
    let cfg = StorefrontConfig::from_env()?;
    Ok(crate::edge::EdgePurge::new(
        cfg.edge_purge_url,
        cfg.edge_purge_token,
    ))
}

/// Every regular file under `dir` as `(relative posix path, bytes)`; symlinks are refused.
fn read_tree(dir: &Path, rel: &str, out: &mut Vec<(String, Vec<u8>)>) -> anyhow::Result<()> {
    for entry in std::fs::read_dir(dir.join(rel))? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow!("non-UTF-8 file name in the artifact"))?;
        let path = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        let kind = entry.file_type()?;
        if kind.is_dir() {
            read_tree(dir, &path, out)?;
        } else if kind.is_file() {
            out.push((path.clone(), std::fs::read(dir.join(&path))?));
        } else {
            bail!("artifact contains a symlink or special file: {path}");
        }
    }
    Ok(())
}

async fn publish_artifacts(
    db: &PgPool,
    root: &Path,
    theme: Option<&str>,
    checkout: Option<&str>,
    theme_source: Option<&Path>,
) -> anyhow::Result<()> {
    let storage = Storage::s3(&S3Config::from_env()?)?;
    let mut out = serde_json::Map::new();
    for (id, kind) in [
        (theme, ArtifactKind::Theme),
        (checkout, ArtifactKind::Checkout),
    ] {
        let Some(id) = id else { continue };
        if !themes::artifact_id_valid(id) {
            bail!("invalid artifact id {id:?}");
        }
        let dir = root.join(id);
        let mut files = Vec::new();
        read_tree(&dir, "", &mut files)?;
        // Exactly the files the manifest lists (the edge verifies the bytes against the content
        // address; `make theme-build` runs `theme-kit verify` before this).
        let tokens = themes::check_artifact(id, kind, &files).map_err(|e| anyhow!("{e}"))?;
        themes::register_artifact(db, &storage, id, kind, tokens.as_ref(), files).await?;
        match kind {
            ArtifactKind::Theme => {
                if let Some(path) = theme_source {
                    let key = themes::store_default_source(db, &storage, id, &std::fs::read(path)?)
                        .await
                        .map_err(|e| anyhow!("{e}"))?;
                    out.insert("theme_source".into(), json!(key));
                }
                let tenants =
                    themes::publish_default(db, commerce::audit::PLATFORM_ACTOR, id).await?;
                out.insert(
                    "theme".into(),
                    json!({ "id": id, "tenants_updated": tenants.len() }),
                );
            }
            ArtifactKind::Checkout => {
                themes::set_channel(db, themes::CHECKOUT, id).await?;
                out.insert("checkout".into(), json!({ "id": id }));
            }
        }
    }
    edge_purge()?.all().await;
    print_json(&serde_json::Value::Object(out))
}

async fn reindex(db: &PgPool, tenant: Option<&str>) -> anyhow::Result<()> {
    let tenants: Vec<(uuid::Uuid, String)> =
        sqlx::query_as("SELECT id, slug FROM platform.tenants WHERE $1::text IS NULL OR slug = $1")
            .bind(tenant)
            .fetch_all(db)
            .await?;
    if tenants.is_empty() {
        bail!("no such tenant");
    }
    let mut queued = Vec::new();
    for (id, slug) in tenants {
        let mut tx = platform::db::tenant_tx(db, id).await?;
        let version = commerce::search::next_version(&mut *tx).await?;
        let job = commerce::search::manual_rebuild_job(id, version);
        let job_id = platform::queue::enqueue(&mut *tx, &job).await?;
        tx.commit().await?;
        queued.push(json!({ "tenant": slug, "job_id": job_id }));
    }
    print_json(&json!({ "queued": queued }))
}

fn print_json(value: &serde_json::Value) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_pasted_address_is_blocked_and_keeps_the_stricter_reason(db: PgPool) {
        let runtime = testkit::runtime_pool(&db, 2).await;
        let (tenant, _) = testkit::tenant(&runtime, "demo").await;
        for reason in ["bounce", "complaint"] {
            suppress_email(&runtime, "demo", " İpek@Example.test\t", reason, None)
                .await
                .unwrap();
        }
        let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
        let stored: Vec<(String, String)> =
            sqlx::query_as("SELECT email, reason FROM email_suppressions")
                .fetch_all(&mut *tx)
                .await
                .unwrap();
        assert_eq!(
            stored,
            [("i\u{307}pek@example.test".into(), "bounce".into())]
        );
    }
}
