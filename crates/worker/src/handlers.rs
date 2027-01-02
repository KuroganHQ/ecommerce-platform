//! Job handlers. Every handler is idempotent (spec §13).

use std::sync::Arc;
use std::time::Duration;

use commerce::ai::{Ai, Outcome, alt_text, chat, plan, proposals, review_summary, shop_start};
use commerce::domain_checks;
use commerce::experiments;
use commerce::feeds::{export, import};
use commerce::insights;
use commerce::marketing::ecomail::{Ecomail, exchange};
use commerce::media::{self, Processed};
use commerce::moving::run as moving;
use commerce::notifications::{self, Step};
use commerce::payments::tatrapay::questions;
use commerce::payments::{bank, events, stripe};
use commerce::portability::{export as data_export, imports as data_imports};
use commerce::pricing::intervals;
use commerce::search::{self, Meili, index::Rebuilt};
use commerce::staff_mail;
use commerce::storefront::PublicUrls;
use commerce::storefront::purge::{self, Purge};
use commerce::themes;
use platform::auth_service::AuthService;
use platform::crypto::SecretBox;
use platform::edge::EdgePurge;
use platform::http::SafeClient;
use platform::mail::Mailer;
use platform::queue::{self, Job};
use platform::storage::Storage;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::runner::{Ctx, Handlers, JobError};

/// Structured log line per outbox event: the default subscriber of every event type.
pub const EVENTS_LOG: &str = queue::JOB_OF_EVERY_EVENT;
/// Hourly retention: finished jobs, dispatched events, expired idempotency keys (A12),
/// zero-result search queries older than 90 days (A20), expired customer sessions and sign-in
/// links, day-old rate-limit rows and IP salts (§14), day-old processed SNS message ids,
/// searches from Google older than 90 days.
pub const MAINTENANCE_CLEANUP: &str = "maintenance.cleanup";

const JOB_RETENTION: Duration = Duration::from_secs(7 * 86_400);

/// Image encoding is CPU-heavy (each encode is single-threaded): one at a time per worker
/// process keeps the other job loops responsive. ponytail: fixed at 1; make it configurable
/// when a dedicated media worker gets more cores.
const MEDIA_CONCURRENCY: usize = 1;

/// Staff invitation email for a `staff.invited` event (spec §11.4, WP9).
pub const STAFF_INVITE_MAIL: &str = "staff.invite_mail";
/// Purges the edge's cached pages an outbox event invalidates (A2, WP13a).
pub const EDGE_PURGE: &str = "edge.purge";

/// Services of the WP13a/WP14 jobs: edge purges, the SSRF-safe fetcher (imports), the public
/// storefront URLs (export feeds) and webhook delivery (`None` without `SECRETS_KEY`); the
/// AI helpers (WP22).
#[derive(Clone)]
pub struct Extra {
    pub edge: EdgePurge,
    pub fetch: SafeClient,
    pub shopify_url: String,
    pub urls: PublicUrls,
    pub ai: Ai,
    pub webhooks: Option<commerce::webhooks::Webhooks>,
    /// Ad-platform forwarding (WP20); `None` without `SECRETS_KEY`.
    pub ads: Option<commerce::adtracking::AdTracking>,
    pub ecomail: Option<Ecomail>,
    pub heureka: Option<commerce::heureka::Heureka>,
    /// WP11: the Fio API poller (token key, API base URL).
    pub fio: Option<Fio>,
    /// WP23: the theme builder (`THEME_BUILDER_URL` + `THEME_BUILDER_TOKEN`).
    pub theme_builder: Option<ThemeBuilder>,
    /// WP12: carriers (tracking), the ČNB client and the Typst renderer.
    pub fulfillment: Option<Fulfillment>,
    pub billing: Option<commerce::billing::Billing>,
    pub search_console: Option<commerce::search_console::SearchConsole>,
    pub github: Option<themes::github::Github>,
    pub admin_origin: String,
    pub domains: Option<domain_checks::Checker>,
}

/// Carrier tracking, ČNB rates, PDF rendering and refund payouts (WP12).
#[derive(Clone)]
pub struct Fulfillment {
    pub carriers: commerce::carriers::Carriers,
    /// Stripe (resumes refunds a crash left unsubmitted).
    pub payments: commerce::payments::Payments,
    pub rates: commerce::invoicing::Rates,
    pub typst: commerce::documents::Typst,
}

/// Fio API polling (WP11). Not `Debug`: it holds the key for stored tokens.
#[derive(Clone)]
pub struct Fio {
    pub secrets: Arc<SecretBox>,
    pub base_url: String,
    pub http: reqwest::Client,
}

impl Extra {
    /// No edge, no allowlisted hosts, default URLs, no Fio polling, the fake AI provider
    /// (tests, tools).
    pub fn disabled() -> Result<Self, platform::http::FetchError> {
        Ok(Self {
            edge: EdgePurge::disabled(),
            fetch: SafeClient::new(Vec::<String>::new())?,
            shopify_url: commerce::moving::shopify::ADMIN_URL.into(),
            urls: PublicUrls::default(),
            ai: Ai::fake(),
            webhooks: None,
            fio: None,
            theme_builder: None,
            fulfillment: None,
            ads: None,
            ecomail: None,
            heureka: None,
            billing: None,
            search_console: None,
            github: None,
            admin_origin: "http://admin.localhost".into(),
            domains: None,
        })
    }
}

/// `customer.email_verified` → link the guest orders placed with that email (A5, WP10).
pub const LINK_GUEST_ORDERS: &str = "orders.link_guest";
/// Payment timeouts (A10): cancel unpaid orders whose payment window closed. Every minute.
pub const PAYMENTS_EXPIRE: &str = "payments.expire";
/// Bank-transfer reminders on day 3 and 6 (spec §10.3). Hourly.
pub const PAYMENTS_REMIND: &str = "payments.remind";
/// Downloads new transactions of accounts with a Fio API token and matches them (A25).
pub const PAYMENTS_FIO_POLL: &str = "payments.fio_poll";
/// WP12: polls carriers for dispatched parcels (shipped, delivered).
pub const SHIPPING_TRACK: &str = "shipping.track";
pub use commerce::adtracking::{DELIVER_JOB as AD_DELIVER_JOB, REFUND_JOB as AD_REFUND_JOB};
pub use commerce::analytics::{PARTITIONS_JOB, ROLLUP_JOB};
pub use commerce::ops::SWEEP_JOB;
pub use commerce::recommendations::ROLLUP_JOB as RECOMMENDATIONS_ROLLUP;
pub use commerce::themes::ThemeBuilder;
pub use commerce::webhooks::{DELIVER_JOB, FANOUT_JOB};

pub fn all(
    storage: Storage,
    meili: Meili,
    mailer: Option<Mailer>,
    auth: Option<AuthService>,
    extra: Extra,
) -> Handlers {
    let encode_slots = Arc::new(Semaphore::new(MEDIA_CONCURRENCY));
    let purge_storage = storage.clone();
    let (import_storage, export_storage) = (storage.clone(), storage.clone());
    let (data_import_storage, data_export_storage) = (storage.clone(), storage.clone());
    let erasure_storage = storage.clone();
    let sweep_storage = storage.clone();
    let (m1, m3, m4, m5) = (meili.clone(), meili.clone(), meili.clone(), meili);
    let (webhooks, app_webhooks) = (extra.webhooks.clone(), extra.webhooks.clone());
    let wp12 = extra.fulfillment.clone();
    let (wp12_expiry, wp12_events) = (wp12.clone(), wp12.clone());
    let (asks_all, asks) = (wp12.clone(), wp12.clone());
    let hosts_stripe = extra
        .fulfillment
        .as_ref()
        .and_then(|f| f.payments.stripe.clone());
    let ads = extra.ads.clone();
    let ecomail = extra.ecomail.clone();
    let heureka = extra.heureka.clone();
    let (admin1, admin2) = (extra.admin_origin.clone(), extra.admin_origin.clone());
    let (ai1, ai2, ai3, ai4, ai5, ai6, ai7, ai8, ai9) = (
        extra.ai.clone(),
        extra.ai.clone(),
        extra.ai.clone(),
        extra.ai.clone(),
        extra.ai.clone(),
        extra.ai.clone(),
        extra.ai.clone(),
        extra.ai.clone(),
        extra.ai.clone(),
    );
    let theme_builder = extra.theme_builder.clone();
    let ai_builder = extra.theme_builder.clone();
    let (theme_storage, ai_storage, alt_storage, start_storage, github_storage) = (
        storage.clone(),
        storage.clone(),
        storage.clone(),
        storage.clone(),
        storage.clone(),
    );
    let (e1, e2, e3, e4) = (extra.clone(), extra.clone(), extra.clone(), extra);
    let data_import_fetch = e2.fetch.clone();
    let mover = moving::Worker {
        storage: storage.clone(),
        fetch: e2.fetch.clone(),
        secrets: e2.webhooks.as_ref().map(|w| w.secrets.clone()),
        shopify_url: e2.shopify_url.clone(),
    };
    let picture_mover = mover.clone();
    let urls = e4.urls.clone();
    let (urls2, urls3, urls4, urls5) = (urls.clone(), urls.clone(), urls.clone(), urls.clone());
    let (f1, f2, f3, f4) = (wp12.clone(), wp12.clone(), wp12.clone(), wp12.clone());
    let f5 = wp12.clone();
    let wp12_track = wp12;
    let (s1, s2, s3) = (storage.clone(), storage.clone(), storage.clone());
    let campaign_urls = e4.urls.clone();
    let flow_event_urls = campaign_urls.clone();
    let domains = e4.domains.clone();
    let flow_tick_urls = campaign_urls.clone();
    let billing = e4.billing.clone();
    let billing_sweep = e4.billing.clone();
    let search_console = e4.search_console.clone();
    let to_github = e4.github.clone();
    let github = move || (to_github.clone(), github_storage.clone());
    let (github1, github2) = (github.clone(), github);
    Handlers::default()
        .register(EDGE_PURGE, move |_ctx, job| {
            edge_purge(job, e1.edge.clone())
        })
        .register(import::JOB, move |ctx, job| {
            feed_import(ctx, job, import_storage.clone(), e2.fetch.clone())
        })
        .register(export::JOB, move |ctx, job| {
            feed_export(ctx, job, export_storage.clone(), e3.urls.clone())
        })
        .register(export::ALL_JOB, feed_export_all)
        .register(data_imports::JOB, move |ctx, job| {
            data_import(
                ctx,
                job,
                data_import_storage.clone(),
                data_import_fetch.clone(),
            )
        })
        .register(moving::JOB, move |ctx, job| {
            move_step(ctx, job, mover.clone())
        })
        .register(moving::PICTURES_JOB, move |ctx, job| {
            move_pictures(ctx, job, picture_mover.clone())
        })
        .register(data_export::JOB, move |ctx, job| {
            data_export_job(ctx, job, data_export_storage.clone())
        })
        .register(commerce::privacy::DELETE_OBJECTS_JOB, move |_ctx, job| {
            erasure_delete_objects(job, erasure_storage.clone())
        })
        .register(search::SYNONYMS_JOB, move |ctx, job| {
            search_synonyms(ctx, job, m4.clone())
        })
        .register(notifications::SEND_JOB, move |ctx, job| {
            mail_send(ctx, job, mailer.clone(), s1.clone())
        })
        .register(commerce::invoicing::ISSUE_JOB, move |ctx, job| {
            invoice_issue(ctx, job, f1.clone())
        })
        .register(commerce::invoicing::RENDER_JOB, move |ctx, job| {
            invoice_render(ctx, job, f2.clone(), s2.clone(), urls2.clone())
        })
        .register(commerce::invoicing::RATES_JOB, move |ctx, job| {
            invoice_rates(ctx, job, f3.clone())
        })
        .register(commerce::documents::RENDER_JOB, move |ctx, job| {
            document_render(ctx, job, f4.clone(), s3.clone())
        })
        .register(commerce::refunds::FINALIZE_JOB, move |ctx, job| {
            refund_finalize(ctx, job, f5.clone(), urls5.clone())
        })
        .register(SHIPPING_TRACK, move |ctx, job| {
            shipping_track(ctx, job, wp12_track.clone(), urls3.clone())
        })
        .register(STAFF_INVITE_MAIL, move |ctx, job| {
            staff_invite_mail(ctx, job, auth.clone())
        })
        .register(staff_mail::ORDER_JOB, move |ctx, job| {
            staff_order_mail(ctx, job, admin1.clone())
        })
        .register(domain_checks::JOB, move |ctx, job| {
            domain_check(ctx, job, domains.clone())
        })
        .register(staff_mail::STOCK_SWEEP_JOB, staff_stock_sweep)
        .register(staff_mail::STOCK_JOB, move |ctx, job| {
            staff_stock_mail(ctx, job, admin2.clone())
        })
        .register(search::INDEX_PRODUCT_JOB, move |ctx, job| {
            search_index_product(ctx, job, m1.clone())
        })
        .register(search::REINDEX_CATEGORY_JOB, search_reindex_category)
        .register(search::SETTINGS_UPGRADE_JOB, search_settings_upgrade)
        .register(search::REBUILD_JOB, move |ctx, job| {
            search_rebuild(ctx, job, m3.clone())
        })
        .register(EVENTS_LOG, events_log)
        .register(commerce::flows::EVENT_JOB, move |ctx, job| {
            flow_event(ctx, job, flow_event_urls.clone())
        })
        .register(commerce::flows::TICK_JOB, move |ctx, job| {
            flow_tick(ctx, job, flow_tick_urls.clone())
        })
        .register(MAINTENANCE_CLEANUP, maintenance_cleanup)
        .register(media::PROCESS_JOB, move |ctx, job| {
            media_process(ctx, job, storage.clone(), encode_slots.clone())
        })
        .register(media::PURGE_JOB, move |_ctx, job| {
            media_purge(job, purge_storage.clone())
        })
        .register(intervals::TRANSITION_JOB, price_transition)
        .register(LINK_GUEST_ORDERS, link_guest_orders)
        .register(
            commerce::marketing::campaigns::BATCH_JOB,
            move |ctx, job| campaign_batch(ctx, job, campaign_urls.clone()),
        )
        .register(PAYMENTS_EXPIRE, move |ctx, job| {
            payments_expire(ctx, job, wp12_expiry.clone(), urls4.clone())
        })
        .register(events::EVENT_JOB, move |ctx, job| {
            provider_event(ctx, job, wp12_events.clone())
        })
        .register(questions::ASK_ALL_JOB, move |ctx, job| {
            ask_all_payments(ctx, job, asks_all.clone())
        })
        .register(questions::ASK_JOB, move |ctx, job| {
            ask_payment(ctx, job, asks.clone())
        })
        .register(commerce::billing::EVENT_JOB, move |ctx, job| {
            billing_event(ctx, job, billing.clone())
        })
        .register(commerce::billing::SWEEP_JOB, move |ctx, _job| {
            sweep_billing(ctx, billing_sweep.clone())
        })
        .register(PAYMENTS_REMIND, move |ctx, job| {
            payments_remind(ctx, job, urls.clone())
        })
        .register(stripe::ALL_HOSTS_JOB, stripe_hosts_all)
        .register(commerce::search_console::DUE_JOB, search_console_due)
        .register(commerce::search_console::READ_JOB, move |ctx, job| {
            search_console_read(ctx, job, search_console.clone())
        })
        .register(stripe::HOSTS_JOB, move |ctx, job| {
            stripe_hosts(ctx, job, hosts_stripe.clone())
        })
        .register(PAYMENTS_FIO_POLL, move |ctx, job| {
            payments_fio_poll(ctx, job, e4.fio.clone())
        })
        .register(ROLLUP_JOB, analytics_rollup)
        .register(PARTITIONS_JOB, analytics_partitions)
        .register(RECOMMENDATIONS_ROLLUP, recommendations_rollup)
        .register(FANOUT_JOB, webhooks_fanout)
        .register(DELIVER_JOB, move |ctx, job| {
            webhooks_deliver(ctx, job, webhooks.clone())
        })
        .register(
            commerce::apps::installs::UNINSTALL_NOTICE_JOB,
            move |ctx, job| app_uninstalled(ctx, job, app_webhooks.clone()),
        )
        .register(AD_DELIVER_JOB, move |ctx, job| {
            ad_deliver(ctx, job, ads.clone())
        })
        .register(AD_REFUND_JOB, ad_refund)
        .register(exchange::TICK_JOB, ecomail_tick)
        .register(exchange::SYNC_JOB, move |ctx, job| {
            ecomail_sync(ctx, job, ecomail.clone())
        })
        .register(commerce::heureka::REPORT_JOB, move |ctx, job| {
            heureka_report(ctx, job, heureka.clone())
        })
        .register(SWEEP_JOB, move |ctx, job| {
            ops_sweep(ctx, job, sweep_storage.clone(), m5.clone())
        })
        .register(proposals::JOB, move |ctx, job| {
            ai_proposal(ctx, job, ai1.clone())
        })
        .register(plan::PLAN_JOB, move |ctx, job| {
            ai_plan(ctx, job, ai2.clone())
        })
        .register(plan::APPLY_JOB, ai_apply)
        .register(review_summary::JOB, move |ctx, job| {
            ai_review_summary(ctx, job, ai4.clone())
        })
        .register(review_summary::BACKFILL_JOB, move |ctx, job| {
            ai_review_summary_backfill(ctx, job, ai7.clone())
        })
        .register(alt_text::JOB, move |ctx, job| {
            ai_alt_text(ctx, job, ai5.clone(), alt_storage.clone())
        })
        .register(chat::JOB, move |ctx, job| ai_chat(ctx, job, ai8.clone()))
        .register(shop_start::JOB, move |ctx, job| {
            ai_shop_start(ctx, job, ai9.clone(), start_storage.clone())
        })
        .register(insights::JOB, move |ctx, job| {
            insights_run(ctx, job, ai6.clone())
        })
        .register(themes::BUILD_JOB, move |_ctx, job| {
            theme_build(job, theme_builder.clone())
        })
        .register(themes::github::SYNC_JOB, move |ctx, job| {
            theme_github(ctx, job, github1())
        })
        .register(themes::github::REPORT_JOB, move |ctx, job| {
            theme_github(ctx, job, github2())
        })
        .register(experiments::GUARDRAILS_JOB, experiment_guardrails)
        .register(themes::MAINTENANCE_JOB, move |ctx, job| {
            theme_maintenance(ctx, job, theme_storage.clone())
        })
        .register(themes::ai_edit::JOB, move |ctx, job| {
            theme_ai_edit(
                ctx,
                job,
                ai_storage.clone(),
                ai3.clone(),
                ai_builder.clone(),
            )
        })
}

async fn theme_github(
    ctx: Ctx,
    job: Job,
    (github, storage): (Option<themes::github::Github>, Storage),
) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent(format!("{} without tenant", job.kind)))?;
    let Some(github) = github else {
        return Ok(());
    };
    let done = if job.kind == themes::github::REPORT_JOB {
        let id = job.payload["revision_id"].as_str();
        let revision = id
            .and_then(|v| Uuid::try_parse(v).ok())
            .ok_or_else(|| JobError::Permanent(format!("{} without revision_id", job.kind)))?;
        themes::github::report(&ctx.db, &github, tenant, revision).await
    } else {
        themes::github::sync(&ctx.db, &github, &storage, tenant).await
    };
    done.map_err(|e| JobError::Retry(e.to_string()))
}

/// WP23: asks the theme builder to build a revision. The builder answers 202 at once and
/// reports progress through its own callbacks; a revision it never picks up is failed by the
/// maintenance job after 30 minutes.
async fn theme_build(job: Job, builder: Option<ThemeBuilder>) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("themes.build without tenant".into()))?;
    let revision = job
        .payload
        .get("revision_id")
        .and_then(|v| v.as_str())
        .and_then(|v| Uuid::try_parse(v).ok())
        .ok_or_else(|| JobError::Permanent("themes.build without revision_id".into()))?;
    let b = builder.ok_or_else(|| {
        JobError::Permanent("theme builder not configured (THEME_BUILDER_URL/TOKEN)".into())
    })?;
    let url = b
        .url
        .join("builds")
        .map_err(|e| JobError::Permanent(e.to_string()))?;
    let res = b
        .http
        .post(url)
        .bearer_auth(&b.token)
        .json(&serde_json::json!({
            "tenant_id": tenant,
            "revision_id": revision,
            "stage": job.payload.get("stage"),
        }))
        .send()
        .await
        .map_err(|e| JobError::Retry(format!("theme builder unreachable: {e}")))?;
    let status = res.status();
    if status.is_success() {
        tracing::info!(%tenant, %revision, "theme build handed to the builder");
        Ok(())
    } else if status.is_client_error() && status != reqwest::StatusCode::TOO_MANY_REQUESTS {
        Err(JobError::Permanent(format!(
            "theme builder refused the build: {status}"
        )))
    } else {
        Err(JobError::Retry(format!("theme builder answered {status}")))
    }
}

/// WP24: the agent loop of one AI theme edit (up to the run's wall-clock limit; the runner
/// heartbeats the lease meanwhile). A retry of a started run only marks it interrupted.
/// ponytail: one job loop is busy for the whole run (one active run per tenant); move the loop
/// to a dedicated queue if many shops edit at once.
async fn theme_ai_edit(
    ctx: Ctx,
    job: Job,
    storage: Storage,
    ai: Ai,
    builder: Option<ThemeBuilder>,
) -> Result<(), JobError> {
    let (tenant, run) = tenant_and(&job, "run_id")?;
    let limits = Default::default();
    match themes::ai_edit::run(
        &ctx.db,
        &storage,
        &ai,
        builder.as_ref(),
        tenant,
        run,
        limits,
    )
    .await
    {
        Ok(()) => Ok(()),
        Err(platform::Error::NotFound) => Err(JobError::Permanent("AI run not found".into())),
        Err(e) => Err(JobError::Retry(e.to_string())),
    }
}

async fn experiment_guardrails(ctx: Ctx, _job: Job) -> Result<(), JobError> {
    let report = experiments::guardrails(&ctx.db, chrono::Utc::now())
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    tracing::info!(?report, "experiment guardrails done");
    Ok(())
}

/// Hourly (WP23): stuck builds fail, artifacts nobody references are deleted.
async fn theme_maintenance(ctx: Ctx, _job: Job, storage: Storage) -> Result<(), JobError> {
    let report = themes::maintenance(&ctx.db, &storage)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    tracing::info!(?report, "theme maintenance done");
    Ok(())
}

/// A11: processes one stored provider event. Mismatches are recorded on the event (never
/// retried); database errors retry.
async fn provider_event(ctx: Ctx, job: Job, f: Option<Fulfillment>) -> Result<(), JobError> {
    let payments = f.map(|f| f.payments).unwrap_or_default();
    let id = job
        .payload
        .get("id")
        .and_then(serde_json::Value::as_str)
        .and_then(|s| s.parse::<Uuid>().ok())
        .ok_or_else(|| JobError::Permanent("provider event job without id".into()))?;
    match events::process_event(&ctx.db, &payments, id).await {
        Ok(outcome) => {
            tracing::info!(event = %id, ?outcome, "provider event processed");
            Ok(())
        }
        Err(platform::Error::NotFound) => Err(JobError::Permanent("unknown event".into())),
        Err(e) => Err(JobError::Retry(e.to_string())),
    }
}

async fn billing_event(
    ctx: Ctx,
    job: Job,
    billing: Option<commerce::billing::Billing>,
) -> Result<(), JobError> {
    let billing = billing.ok_or_else(|| JobError::Retry("billing is not configured".into()))?;
    let id = job
        .payload
        .get("id")
        .and_then(serde_json::Value::as_str)
        .and_then(|s| s.parse::<Uuid>().ok())
        .ok_or_else(|| JobError::Permanent("billing event job without id".into()))?;
    match commerce::billing::process_event(&ctx.db, &billing, id).await {
        Ok(outcome) => {
            tracing::info!(event = %id, ?outcome, "billing event processed");
            Ok(())
        }
        Err(platform::Error::NotFound) => Err(JobError::Permanent("unknown event".into())),
        Err(e) => Err(JobError::Retry(e.to_string())),
    }
}

async fn sweep_billing(
    ctx: Ctx,
    billing: Option<commerce::billing::Billing>,
) -> Result<(), JobError> {
    let Some(billing) = billing else {
        return Ok(());
    };
    commerce::billing::sweep(&ctx.db, &billing)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

fn ai_outcome(r: Result<Outcome, platform::Error>) -> Result<(), JobError> {
    match r {
        Ok(Outcome::Done) => Ok(()),
        Ok(Outcome::Retry(reason)) => Err(JobError::Retry(reason)),
        Err(platform::Error::NotFound) => Err(JobError::Permanent("record not found".into())),
        Err(e) => Err(JobError::Retry(e.to_string())),
    }
}

/// Generates an AI proposal (WP22); provider outages are retried, then the proposal fails.
async fn ai_proposal(ctx: Ctx, job: Job, ai: Ai) -> Result<(), JobError> {
    let (tenant, id) = tenant_and(&job, "proposal_id")?;
    let last = job.attempts >= job.max_attempts;
    ai_outcome(proposals::run(&ctx.db, &ai, tenant, id, last).await)
}

/// Plans a bulk edit: model output -> validation -> targets -> preview.
async fn ai_plan(ctx: Ctx, job: Job, ai: Ai) -> Result<(), JobError> {
    let (tenant, id) = tenant_and(&job, "plan_id")?;
    let last = job.attempts >= job.max_attempts;
    ai_outcome(plan::run_plan(&ctx.db, &ai, tenant, id, last).await)
}

async fn ai_review_summary(ctx: Ctx, job: Job, ai: Ai) -> Result<(), JobError> {
    let (tenant, product_id) = tenant_and(&job, "product_id")?;
    let last = job.attempts >= job.max_attempts;
    ai_outcome(review_summary::run(&ctx.db, &ai, tenant, product_id, last).await)
}

async fn ai_review_summary_backfill(ctx: Ctx, job: Job, ai: Ai) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent(format!("{} without tenant", job.kind)))?;
    let version = job
        .payload
        .get("version")
        .and_then(serde_json::Value::as_i64)
        .ok_or_else(|| JobError::Permanent("payload has no version".into()))?;
    review_summary::backfill(&ctx.db, &ai, tenant, version)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

async fn ai_alt_text(ctx: Ctx, job: Job, ai: Ai, storage: Storage) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent(format!("{} without tenant", job.kind)))?;
    let payload: alt_text::Payload = serde_json::from_value(job.payload.clone())
        .map_err(|e| JobError::Permanent(format!("bad payload: {e}")))?;
    let last = job.attempts >= job.max_attempts;
    ai_outcome(alt_text::run(&ctx.db, &ai, &storage, tenant, payload, last).await)
}

async fn ai_shop_start(ctx: Ctx, job: Job, ai: Ai, storage: Storage) -> Result<(), JobError> {
    let (tenant, id) = tenant_and(&job, "proposal_id")?;
    let last = job.attempts >= job.max_attempts;
    ai_outcome(shop_start::run(&ctx.db, &storage, &ai, tenant, id, last).await)
}

async fn ai_chat(ctx: Ctx, job: Job, ai: Ai) -> Result<(), JobError> {
    let (tenant, id) = tenant_and(&job, "message_id")?;
    let last = job.attempts >= job.max_attempts;
    ai_outcome(chat::run::run(&ctx.db, &ai, tenant, id, Default::default(), last).await)
}

async fn insights_run(ctx: Ctx, job: Job, ai: Ai) -> Result<(), JobError> {
    let Some(tenant) = job.tenant_id else {
        let slot = job.payload.get("slot").and_then(serde_json::Value::as_i64);
        let day = slot
            .filter(|s| s.rem_euclid(24) >= insights::EARLIEST_RUN_HOUR_UTC)
            .and_then(|s| chrono::DateTime::from_timestamp(s.checked_mul(3600)?, 0))
            .and_then(|at| at.date_naive().pred_opt());
        if let Some(day) = day {
            let tenants = sqlx::query_scalar!("SELECT id FROM platform.tenants ORDER BY id")
                .fetch_all(&ctx.db)
                .await?;
            for t in tenants {
                queue::enqueue(&ctx.db, &insights::job(t, day)).await?;
            }
        }
        return Ok(());
    };
    let day = job
        .payload
        .get("day")
        .and_then(|v| v.as_str())
        .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        .ok_or_else(|| JobError::Permanent("payload has no day".into()))?;
    if day < chrono::Utc::now().date_naive() - chrono::Days::new(1) {
        tracing::info!(%tenant, %day, "insights run superseded by a newer day");
        return Ok(());
    }
    let last = job.attempts >= job.max_attempts;
    ai_outcome(insights::run(&ctx.db, &ai, tenant, day, last).await)
}

/// Applies a confirmed bulk plan, one product per transaction (resumable).
async fn ai_apply(ctx: Ctx, job: Job) -> Result<(), JobError> {
    let (tenant, id) = tenant_and(&job, "plan_id")?;
    let last = job.attempts >= job.max_attempts;
    ai_outcome(plan::run_apply(&ctx.db, tenant, id, last).await)
}

async fn payments_remind(ctx: Ctx, _job: Job, urls: PublicUrls) -> Result<(), JobError> {
    let sent = commerce::checkout::send_payment_reminders(&ctx.db, &urls, 500)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    if sent > 0 {
        tracing::info!(sent, "payment reminders sent");
    }
    Ok(())
}

/// Polls every account with a Fio token; one failing account does not stop the others.
async fn payments_fio_poll(ctx: Ctx, _job: Job, fio: Option<Fio>) -> Result<(), JobError> {
    let accounts = bank::fio_accounts(&ctx.db)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    let Some(fio) = fio else {
        if !accounts.is_empty() {
            tracing::warn!("Fio tokens are stored but SECRETS_KEY is not set: no polling");
        }
        return Ok(());
    };
    for acc in accounts {
        match bank::poll_fio(
            &ctx.db,
            &fio.http,
            &fio.secrets,
            &fio.base_url,
            &acc,
            chrono::Utc::now(),
        )
        .await
        {
            Ok(r) => tracing::info!(tenant = %acc.tenant_id, account = %acc.bank_account_id,
                imported = r.imported, matched = r.matched, "fio statement polled"),
            Err(e) => tracing::warn!(tenant = %acc.tenant_id, account = %acc.bank_account_id,
                error = %e, "fio polling failed"),
        }
    }
    Ok(())
}

/// Delivers one email (A14). A message that could not be handed over is retried with backoff
/// until the message itself gives up (`failed`, see `notifications::deliver`).
async fn mail_send(
    ctx: Ctx,
    job: Job,
    mailer: Option<Mailer>,
    storage: Storage,
) -> Result<(), JobError> {
    let (tenant, message) = tenant_and(&job, "message_id")?;
    // Retried with backoff (the message stays `pending`); the hourly reconciliation requeues
    // it if the job gives up before mail is configured.
    let mailer = mailer.ok_or_else(|| {
        JobError::Retry("mail is not configured (MAIL_TRANSACTIONAL_SMTP_URL, ...)".into())
    })?;
    match notifications::deliver(&ctx.db, &mailer, Some(&storage), tenant, message).await {
        Ok(Step::Done) => Ok(()),
        Ok(Step::Retry(reason)) => Err(JobError::Retry(reason)),
        Err(e) => Err(JobError::Retry(e.to_string())),
    }
}

/// `staff.invited` → the invitation email through the mail pipeline (idempotent).
async fn staff_invite_mail(ctx: Ctx, job: Job, auth: Option<AuthService>) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("staff invitation without tenant".into()))?;
    let event = job.payload.get("payload").cloned().unwrap_or_default();
    let member = event
        .get("member_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| JobError::Permanent("payload has no member_id".into()))?;
    let callback = event
        .get("callback_url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| JobError::Permanent("payload has no callback_url".into()))?;
    // Retried until the auth service is configured and reachable.
    let auth = auth.ok_or_else(|| JobError::Retry("AUTH_INTERNAL_URL is not configured".into()))?;
    commerce::staff::send_invitation(&ctx.db, &auth, tenant, member, callback)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

async fn staff_order_mail(ctx: Ctx, job: Job, admin: String) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("new order without tenant".into()))?;
    let order = job
        .payload
        .pointer("/payload/order_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| JobError::Permanent("payload has no order_id".into()))?;
    let event = job.payload["type"].as_str().unwrap_or_default();
    staff_mail::new_order(&ctx.db, &admin, tenant, order, event)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

async fn staff_stock_sweep(ctx: Ctx, job: Job) -> Result<(), JobError> {
    let at = job
        .payload
        .get("slot")
        .and_then(serde_json::Value::as_i64)
        .and_then(|slot| chrono::DateTime::from_timestamp(slot.checked_mul(3600)?, 0))
        .ok_or_else(|| JobError::Permanent("payload has no slot".into()))?;
    let tenants =
        sqlx::query_scalar!("SELECT id FROM platform.tenants WHERE status = 'active' ORDER BY id")
            .fetch_all(&ctx.db)
            .await?;
    for shop_job in tenants
        .into_iter()
        .filter_map(|t| staff_mail::morning_stock_job(t, at))
    {
        queue::enqueue(&ctx.db, &shop_job).await?;
    }
    Ok(())
}

async fn domain_check(
    ctx: Ctx,
    job: Job,
    checker: Option<domain_checks::Checker>,
) -> Result<(), JobError> {
    let checker =
        checker.ok_or_else(|| JobError::Retry("domain checks are not configured".into()))?;
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("domain check without tenant".into()))?;
    domain_checks::run(&ctx.db, &checker, tenant, &job.payload)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

async fn staff_stock_mail(ctx: Ctx, job: Job, admin: String) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("stock email without tenant".into()))?;
    let day = job
        .payload
        .get("day")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .ok_or_else(|| JobError::Permanent("payload has no day".into()))?;
    staff_mail::stock(&ctx.db, &admin, tenant, day)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

/// Purges what an outbox event invalidates. Best effort: the edge TTLs bound staleness.
async fn edge_purge(job: Job, edge: EdgePurge) -> Result<(), JobError> {
    let Some(tenant) = job.tenant_id else {
        return Ok(());
    };
    let event_type = job
        .payload
        .get("type")
        .and_then(|t| t.as_str())
        .unwrap_or("");
    let payload = job.payload.get("payload").cloned().unwrap_or_default();
    match purge::for_event(event_type, &payload) {
        Some(Purge::Tenant) => edge.tenant(tenant).await,
        Some(Purge::Tags(tags)) => edge.tags(tenant, &tags).await,
        None => {}
    }
    Ok(())
}

/// A feed import step (`analyze` or `apply`); feed problems end the run as `failed`.
async fn feed_import(
    ctx: Ctx,
    job: Job,
    storage: Storage,
    fetch: SafeClient,
) -> Result<(), JobError> {
    let (tenant, run) = tenant_and(&job, "run_id")?;
    let step = job
        .payload
        .get("step")
        .and_then(|s| s.as_str())
        .unwrap_or("analyze")
        .to_owned();
    match import::run_step(&ctx.db, &storage, &fetch, tenant, run, &step).await {
        Ok(()) => Ok(()),
        Err(e) if job.attempts >= job.max_attempts => {
            tracing::error!(%run, error = %e, "feed import gave up");
            import::fail(
                &ctx.db,
                tenant,
                run,
                "the import failed repeatedly; try again",
            )
            .await
            .map_err(|e| JobError::Retry(e.to_string()))?;
            Err(JobError::Permanent(e.to_string()))
        }
        Err(e) => Err(JobError::Retry(e.to_string())),
    }
}

/// CSV import step (WP13b): `analyze` or `apply`.
async fn data_import(
    ctx: Ctx,
    job: Job,
    storage: Storage,
    fetch: SafeClient,
) -> Result<(), JobError> {
    let (tenant, id) = tenant_and(&job, "import_id")?;
    let step = job
        .payload
        .get("step")
        .and_then(|s| s.as_str())
        .unwrap_or("analyze")
        .to_owned();
    match data_imports::run_step(&ctx.db, &storage, &fetch, tenant, id, &step).await {
        Ok(()) => Ok(()),
        Err(e) if job.attempts >= job.max_attempts => {
            tracing::error!(%id, error = %e, "data import gave up");
            data_imports::fail(
                &ctx.db,
                tenant,
                id,
                "the import failed repeatedly; try again",
            )
            .await
            .map_err(|e| JobError::Retry(e.to_string()))?;
            Err(JobError::Permanent(e.to_string()))
        }
        Err(e) => Err(JobError::Retry(e.to_string())),
    }
}

async fn move_step(ctx: Ctx, job: Job, worker: moving::Worker) -> Result<(), JobError> {
    let (tenant, id) = tenant_and(&job, "move_id")?;
    let turn = job.payload["turn"]
        .as_i64()
        .and_then(|t| i32::try_from(t).ok())
        .ok_or_else(|| JobError::Permanent("payload has no turn".into()))?;
    match moving::step(&ctx.db, &worker, tenant, id, turn).await {
        Ok(()) => Ok(()),
        Err(e) if job.attempts >= job.max_attempts => {
            tracing::error!(%id, turn, error = %e, "a move stopped");
            moving::fail(&ctx.db, tenant, (id, turn), "unexpected", "")
                .await
                .map_err(|e| JobError::Retry(e.to_string()))?;
            Err(JobError::Permanent(e.to_string()))
        }
        Err(e) => Err(JobError::Retry(e.to_string())),
    }
}

async fn move_pictures(ctx: Ctx, job: Job, worker: moving::Worker) -> Result<(), JobError> {
    let (tenant, id) = tenant_and(&job, "move_id")?;
    let chain = job.payload["chain"]
        .as_str()
        .and_then(|v| Uuid::try_parse(v).ok())
        .ok_or_else(|| JobError::Permanent("payload has no chain".into()))?;
    let n = job.payload["n"].as_u64().unwrap_or(0);
    moving::pictures_step(&ctx.db, &worker, tenant, id, (chain, n))
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

/// Deletes the private files of a GDPR erasure (WP13b); retried until every one is gone.
async fn erasure_delete_objects(job: Job, storage: Storage) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("erasure job without tenant".into()))?;
    let keys: Vec<String> = job
        .payload
        .get("keys")
        .and_then(|k| serde_json::from_value(k.clone()).ok())
        .ok_or_else(|| JobError::Permanent("payload has no keys".into()))?;
    commerce::privacy::delete_objects(&storage, tenant, &keys)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

/// Full tenant export (WP13b).
async fn data_export_job(ctx: Ctx, job: Job, storage: Storage) -> Result<(), JobError> {
    let (tenant, id) = tenant_and(&job, "export_id")?;
    match data_export::run(&ctx.db, &storage, tenant, id).await {
        Ok(()) => Ok(()),
        Err(e) if job.attempts >= job.max_attempts => {
            tracing::error!(%id, error = %e, "data export gave up");
            data_export::fail(
                &ctx.db,
                tenant,
                id,
                "the export failed repeatedly; try again",
            )
            .await
            .map_err(|e| JobError::Retry(e.to_string()))?;
            Err(JobError::Permanent(e.to_string()))
        }
        Err(e) => Err(JobError::Retry(e.to_string())),
    }
}

async fn feed_export(
    ctx: Ctx,
    job: Job,
    storage: Storage,
    urls: PublicUrls,
) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("feed export without tenant".into()))?;
    let written = export::generate(&ctx.db, &storage, &urls, tenant)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    tracing::info!(%tenant, written, "export feeds generated");
    Ok(())
}

/// Hourly: one export job per tenant (idempotent per hour).
async fn feed_export_all(ctx: Ctx, _job: Job) -> Result<(), JobError> {
    let tenants = sqlx::query_scalar!("SELECT id FROM platform.tenants WHERE status = 'active'")
        .fetch_all(&ctx.db)
        .await?;
    let now = chrono::Utc::now();
    for tenant in &tenants {
        let mut job = export::job(*tenant, now, false);
        job.idempotency_key = Some(format!(
            "{}:{tenant}:h{}",
            export::JOB,
            now.timestamp() / 3600
        ));
        queue::enqueue(&ctx.db, &job).await?;
    }
    tracing::info!(tenants = tenants.len(), "export feed jobs queued");
    Ok(())
}

async fn stripe_hosts_all(ctx: Ctx, _job: Job) -> Result<(), JobError> {
    let tenants = sqlx::query_scalar!("SELECT id FROM platform.tenants WHERE status = 'active'")
        .fetch_all(&ctx.db)
        .await?;
    for tenant in tenants {
        queue::enqueue(&ctx.db, &stripe::hosts_job(tenant)).await?;
    }
    Ok(())
}

async fn search_console_due(ctx: Ctx, job: Job) -> Result<(), JobError> {
    let failed = |e: platform::Error| JobError::Retry(e.to_string());
    for tenant in commerce::search_console::due(&ctx.db)
        .await
        .map_err(failed)?
    {
        let mut read = commerce::search_console::read_job(tenant);
        read.idempotency_key = Some(format!("{}:{tenant}:{}", read.kind, job.id));
        queue::enqueue(&ctx.db, &read).await?;
    }
    Ok(())
}

async fn search_console_read(
    ctx: Ctx,
    job: Job,
    google: Option<commerce::search_console::SearchConsole>,
) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("search console read without tenant".into()))?;
    let Some(google) = google else {
        return Ok(());
    };
    commerce::search_console::read(&ctx.db, &google, tenant, chrono::Utc::now())
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

async fn stripe_hosts(ctx: Ctx, job: Job, client: Option<stripe::Stripe>) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("paying hosts without tenant".into()))?;
    let Some(client) = client else {
        return Ok(());
    };
    let added = stripe::register_hosts(&ctx.db, &client, tenant)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    if added > 0 {
        tracing::info!(%tenant, added, "paying hosts registered at Stripe");
    }
    Ok(())
}

/// Applies the tenant's synonyms to its indexes.
async fn search_synonyms(ctx: Ctx, job: Job, meili: Meili) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("synonyms without tenant".into()))?;
    search::index::apply_synonyms(&ctx.db, &meili, tenant)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

/// A scheduled price change (sale start/end) took effect: publish `price.changed` (A18).
async fn price_transition(ctx: Ctx, job: Job) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("price transition without tenant".into()))?;
    let at = job
        .payload
        .get("at")
        .and_then(|v| v.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .ok_or_else(|| JobError::Permanent("payload has no valid `at`".into()))?
        .with_timezone(&chrono::Utc);
    let mut tx = platform::db::tenant_tx(&ctx.db, tenant).await?;
    let published = intervals::publish_transitions(&mut tx, at)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    tx.commit().await?;
    tracing::info!(%tenant, %at, published, "price transition published");
    Ok(())
}

fn tenant_and(job: &Job, field: &str) -> Result<(Uuid, Uuid), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent(format!("{} without tenant", job.kind)))?;
    let id = job
        .payload
        .get(field)
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| JobError::Permanent(format!("payload has no {field}")))?;
    Ok((tenant, id))
}

/// (Re)indexes one product; stale versions are dropped (spec A27).
async fn search_index_product(ctx: Ctx, job: Job, meili: Meili) -> Result<(), JobError> {
    let (tenant, product) = tenant_and(&job, "product_id")?;
    let version = search::job_version(&job.payload);
    let outcome = search::index::index_product(&ctx.db, &meili, tenant, product, version)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    tracing::debug!(%tenant, %product, ?outcome, "product indexed");
    Ok(())
}

/// A category was renamed or moved: reindex the products in its subtree.
async fn search_reindex_category(ctx: Ctx, job: Job) -> Result<(), JobError> {
    let (tenant, category) = tenant_and(&job, "category_id")?;
    let mut tx = platform::db::tenant_tx(&ctx.db, tenant).await?;
    let products = search::index::category_products(&mut tx, category)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    let version = search::next_version(&mut *tx).await?;
    for product in &products {
        queue::enqueue(
            &mut *tx,
            &search::index_product_job(tenant, *product, version),
        )
        .await?;
    }
    tx.commit().await?;
    tracing::info!(%tenant, %category, products = products.len(), "category reindex queued");
    Ok(())
}

async fn search_settings_upgrade(ctx: Ctx, _job: Job) -> Result<(), JobError> {
    let tenants = search::index::queue_settings_upgrades(&ctx.db)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    if tenants > 0 {
        tracing::info!(tenants, "search settings upgrade rebuilds queued");
    }
    Ok(())
}

async fn search_rebuild(ctx: Ctx, job: Job, meili: Meili) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("search rebuild without tenant".into()))?;
    let version = search::job_version(&job.payload);
    match search::index::rebuild(&ctx.db, &meili, tenant, job.id, version).await {
        Ok(Rebuilt::Done | Rebuilt::Stale) => Ok(()),
        // Runs again after the current rebuild (backoff), so late changes are not lost.
        Ok(Rebuilt::Busy) => Err(JobError::Retry(
            "another rebuild of this tenant is running".into(),
        )),
        Err(e) => Err(JobError::Retry(e.to_string())),
    }
}

async fn events_log(_ctx: Ctx, job: Job) -> Result<(), JobError> {
    let event_type = job
        .payload
        .get("type")
        .and_then(|t| t.as_str())
        .ok_or_else(|| JobError::Permanent("payload has no event type".into()))?;
    // Ids only: payloads may carry personal data.
    tracing::info!(
        event_type,
        event_id = job
            .payload
            .get("event_id")
            .and_then(serde_json::Value::as_i64),
        tenant_id = job.tenant_id.map(tracing::field::display),
        "event"
    );
    Ok(())
}

async fn flow_event(ctx: Ctx, job: Job, urls: PublicUrls) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("flow event without tenant".into()))?;
    let kind = job
        .payload
        .get("type")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| JobError::Permanent("flow event without type".into()))?;
    let payload = job
        .payload
        .get("payload")
        .ok_or_else(|| JobError::Permanent("flow event without payload".into()))?;
    let mut tx = platform::db::tenant_tx(&ctx.db, tenant).await?;
    let now = commerce::flows::effective_now(&mut tx)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    commerce::flows::on_event(&mut tx, &urls, kind, payload, now)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    tx.commit().await?;
    Ok(())
}

async fn flow_tick(ctx: Ctx, _job: Job, urls: PublicUrls) -> Result<(), JobError> {
    let tenants = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM platform.tenants WHERE status='active' ORDER BY id",
    )
    .fetch_all(&ctx.db)
    .await?;
    for tenant in tenants {
        let mut tx = platform::db::tenant_tx(&ctx.db, tenant).await?;
        let now = commerce::flows::effective_now(&mut tx)
            .await
            .map_err(|e| JobError::Retry(e.to_string()))?;
        commerce::flows::enroll_due(&mut tx, now)
            .await
            .map_err(|e| JobError::Retry(e.to_string()))?;
        commerce::flows::execute_due(&mut tx, &urls, now)
            .await
            .map_err(|e| JobError::Retry(e.to_string()))?;
        tx.commit().await?;
    }
    Ok(())
}

async fn maintenance_cleanup(ctx: Ctx, _job: Job) -> Result<(), JobError> {
    let queue_rows = queue::purge(&ctx.db, JOB_RETENTION).await?;
    let keys = sqlx::query_scalar!(r#"SELECT platform.purge_idempotency_keys() AS "n!""#)
        .fetch_one(&ctx.db)
        .await?;
    let zero_results =
        sqlx::query_scalar!(r#"SELECT platform.purge_search_zero_results() AS "n!""#)
            .fetch_one(&ctx.db)
            .await?;
    let customer_auth = sqlx::query_scalar!(r#"SELECT platform.purge_customer_auth() AS "n!""#)
        .fetch_one(&ctx.db)
        .await?;
    let flow_watch_quotas: i64 =
        sqlx::query_scalar("SELECT platform.purge_flow_watch_mail_quotas()")
            .fetch_one(&ctx.db)
            .await?;
    let ad_deliveries = sqlx::query_scalar!(r#"SELECT platform.purge_ad_deliveries() AS "n!""#)
        .fetch_one(&ctx.db)
        .await?;
    let searches = sqlx::query_scalar!(r#"SELECT platform.purge_search_console_rows() AS "n!""#)
        .fetch_one(&ctx.db)
        .await?;
    let sns_messages = sqlx::query!(
        "DELETE FROM platform.sns_messages WHERE received_at < now() - interval '1 day'"
    )
    .execute(&ctx.db)
    .await?
    .rows_affected();
    // A14: deliveries whose job died (or whose worker died mid-send) get a new job.
    let stalled = notifications::reconcile_jobs(&ctx.db)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    for job in &stalled {
        queue::enqueue(&ctx.db, job).await?;
    }
    tracing::info!(
        queue_rows,
        stalled_emails = stalled.len(),
        idempotency_keys = keys,
        zero_results,
        customer_auth,
        flow_watch_quotas,
        ad_deliveries,
        searches,
        sns_messages,
        "cleanup done"
    );
    Ok(())
}

fn tenant_and_asset(job: &Job) -> Result<(Uuid, Uuid), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("media job without tenant".into()))?;
    let asset = job
        .payload
        .get("asset_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| JobError::Permanent("payload has no asset_id".into()))?;
    Ok((tenant, asset))
}

async fn media_process(
    ctx: Ctx,
    job: Job,
    storage: Storage,
    slots: Arc<Semaphore>,
) -> Result<(), JobError> {
    let (tenant, asset) = tenant_and_asset(&job)?;
    let _slot = slots
        .acquire()
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    let outcome = match media::process(&ctx.db, &storage, tenant, asset).await {
        Ok(outcome) => outcome,
        // Last attempt: record the failure on the asset instead of leaving it `processing`.
        Err(e) if job.attempts >= job.max_attempts => {
            tracing::error!(%asset, error = %e, "media processing gave up");
            media::mark_failed(
                &ctx.db,
                tenant,
                asset,
                "processing failed repeatedly; upload the image again",
            )
            .await
            .map_err(|e| JobError::Retry(e.to_string()))?;
            return Err(JobError::Permanent(e.to_string()));
        }
        Err(e) => return Err(JobError::Retry(e.to_string())),
    };
    tracing::info!(%asset, ?outcome, "media processed");
    if outcome == Processed::Failed {
        tracing::warn!(%asset, "image could not be decoded; asset marked failed");
    }
    Ok(())
}

async fn media_purge(job: Job, storage: Storage) -> Result<(), JobError> {
    let keys = |field: &str| -> Result<Vec<String>, JobError> {
        serde_json::from_value(job.payload.get(field).cloned().unwrap_or_default())
            .map_err(|e| JobError::Permanent(format!("{field}: {e}")))
    };
    media::purge(&storage, &keys("private")?, &keys("public")?)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

/// `customer.email_verified` (A5): the address is proven, so its guest orders join the account.
async fn link_guest_orders(ctx: Ctx, job: Job) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("guest linking without tenant".into()))?;
    let customer = job
        .payload
        .pointer("/payload/customer_id")
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| JobError::Permanent("payload has no customer_id".into()))?;
    let mut tx = platform::db::tenant_tx(&ctx.db, tenant).await?;
    let linked = commerce::orders::link_guest_orders(&mut tx, customer)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    // WP18: newsletter subscribers with the proven address join the customer too.
    let subscribers = commerce::marketing::subscribers::link_customer(&mut tx, customer)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    tx.commit().await?;
    tracing::info!(%tenant, %customer, linked, subscribers, "guest orders linked");
    Ok(())
}

/// One batch of a campaign (WP18): up to 500 members within the tenant's rate window; the
/// next batch job is enqueued by the batch itself (same transaction).
async fn campaign_batch(ctx: Ctx, job: Job, urls: PublicUrls) -> Result<(), JobError> {
    let (tenant, campaign) = tenant_and(&job, "campaign_id")?;
    let b = commerce::marketing::campaigns::run_batch(
        &ctx.db,
        &urls,
        tenant,
        campaign,
        chrono::Utc::now(),
    )
    .await
    .map_err(|e| JobError::Retry(e.to_string()))?;
    tracing::info!(%tenant, %campaign, sent = b.sent, skipped = b.skipped, done = b.done,
        "campaign batch");
    Ok(())
}

/// A10: cancels unpaid orders whose payment window closed and releases their stock; the
/// customer gets the cancellation email (WP12).
async fn ecomail_tick(ctx: Ctx, job: Job) -> Result<(), JobError> {
    let shops = sqlx::query_scalar!(r#"SELECT platform.ecomail_shops() AS "tenant!""#)
        .fetch_all(&ctx.db)
        .await?;
    for tenant in shops {
        let mut sync = queue::NewJob::new(exchange::SYNC_JOB, serde_json::json!({}));
        sync.tenant_id = Some(tenant);
        sync.max_attempts = 1;
        sync.idempotency_key = Some(format!("{}:{tenant}:{}", exchange::SYNC_JOB, job.id));
        queue::enqueue(&ctx.db, &sync).await?;
    }
    Ok(())
}

async fn ecomail_sync(ctx: Ctx, job: Job, ecomail: Option<Ecomail>) -> Result<(), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("ecomail.sync without tenant".into()))?;
    let Some(ecomail) = ecomail else {
        tracing::warn!("an Ecomail key is stored but SECRETS_KEY is not set: no exchange");
        return Ok(());
    };
    exchange::sync(&ctx.db, &ecomail, tenant)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

async fn ask_all_payments(ctx: Ctx, _job: Job, f: Option<Fulfillment>) -> Result<(), JobError> {
    let payments = f.map(|f| f.payments).unwrap_or_default();
    questions::ask_due(&ctx.db, &payments, 500)
        .await
        .map(drop)
        .map_err(|e| JobError::Retry(e.to_string()))
}

async fn ask_payment(ctx: Ctx, job: Job, f: Option<Fulfillment>) -> Result<(), JobError> {
    let (tenant, attempt) = tenant_and(&job, "attempt_id")?;
    let payments = f.map(|f| f.payments).unwrap_or_default();
    questions::ask_now(&ctx.db, &payments, tenant, attempt)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

async fn payments_expire(
    ctx: Ctx,
    _job: Job,
    f: Option<Fulfillment>,
    urls: PublicUrls,
) -> Result<(), JobError> {
    let payments = f.map(|f| f.payments).unwrap_or_default();
    let expired = commerce::payments::expire_due(&ctx.db, &payments, &urls, 500)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    if expired > 0 {
        tracing::info!(expired, "unpaid orders and changes expired");
    }
    Ok(())
}

/// Hourly: today's and yesterday's `daily_metrics` of every tenant; once a day (02:00 UTC
/// slot) the last 14 days, so an outage or late events leave no permanent gap.
async fn analytics_rollup(ctx: Ctx, job: Job) -> Result<(), JobError> {
    let today = commerce::invoicing::prague::date(chrono::Utc::now());
    let slot = job.payload.get("slot").and_then(serde_json::Value::as_i64);
    let days: u64 = if slot.is_some_and(|s| s.rem_euclid(24) == 2) {
        14
    } else {
        2
    };
    let tenants = sqlx::query_scalar!("SELECT id FROM platform.tenants ORDER BY id")
        .fetch_all(&ctx.db)
        .await?;
    for tenant in &tenants {
        let mut tx = platform::db::tenant_tx(&ctx.db, *tenant).await?;
        for back in 0..days {
            let day = today - chrono::Days::new(back);
            commerce::analytics::rollup(&mut tx, day)
                .await
                .map_err(|e| JobError::Retry(e.to_string()))?;
        }
        tx.commit().await?;
    }
    tracing::info!(tenants = tenants.len(), "analytics rollup done");
    Ok(())
}

/// Above this many changed products one index rebuild replaces the per-product jobs.
const REINDEX_REBUILD_OVER: usize = 1000;

/// Hourly (WP17): product stats of today and yesterday (everything retained, 400 days, at the
/// 03:00 UTC slot, on a tenant's first run or on a `backfill` request), co-purchases,
/// scores, customer affinity; then reindexes the products whose search popularity moved. The
/// rollup marks them; a second transaction takes the marks and enqueues the jobs, so their
/// version is drawn after the change committed (A27) and a crash in between only delays them.
async fn recommendations_rollup(ctx: Ctx, job: Job) -> Result<(), JobError> {
    use commerce::recommendations::rollup;
    let now = chrono::Utc::now();
    let slot = job.payload.get("slot").and_then(serde_json::Value::as_i64);
    let nightly = slot.is_some_and(|s| s.rem_euclid(24) == 3);
    let backfill = job.payload.get("backfill") == Some(&serde_json::Value::Bool(true));
    let tenants = match job.tenant_id {
        Some(t) => vec![t],
        None => {
            sqlx::query_scalar!("SELECT id FROM platform.tenants ORDER BY id")
                .fetch_all(&ctx.db)
                .await?
        }
    };
    let retry = |e: platform::Error| JobError::Retry(e.to_string());
    for tenant in &tenants {
        let mut tx = platform::db::tenant_tx(&ctx.db, *tenant).await?;
        let days = if backfill || !rollup::has_stats(&mut tx).await.map_err(retry)? {
            rollup::BACKFILL_DAYS
        } else if nightly {
            rollup::NIGHTLY_DAYS
        } else {
            2
        };
        rollup::run(&mut tx, now, days).await.map_err(retry)?;
        tx.commit().await?;

        let mut tx = platform::db::tenant_tx(&ctx.db, *tenant).await?;
        let changed = rollup::take_reindex(&mut tx).await.map_err(retry)?;
        if changed.is_empty() {
            continue;
        }
        let version = search::next_version(&mut *tx).await?;
        if changed.len() > REINDEX_REBUILD_OVER {
            queue::enqueue(&mut *tx, &search::rebuild_job(*tenant, version)).await?;
        } else {
            for product in &changed {
                queue::enqueue(
                    &mut *tx,
                    &search::index_product_job(*tenant, *product, version),
                )
                .await?;
            }
        }
        tx.commit().await?;
        tracing::info!(%tenant, changed = changed.len(), "search popularity changed");
    }
    tracing::info!(tenants = tenants.len(), "recommendations rollup done");
    Ok(())
}

async fn analytics_partitions(ctx: Ctx, _job: Job) -> Result<(), JobError> {
    let created = sqlx::query_scalar!(r#"SELECT platform.ensure_event_partitions(2) AS "n!""#)
        .fetch_one(&ctx.db)
        .await?;
    let dropped = sqlx::query_scalar!(r#"SELECT platform.drop_event_partitions(13) AS "n!""#)
        .fetch_one(&ctx.db)
        .await?;
    let assignments_purged =
        sqlx::query_scalar!(r#"SELECT platform.purge_experiment_assignments() AS "n!""#)
            .fetch_one(&ctx.db)
            .await?;
    tracing::info!(
        created,
        dropped,
        assignments_purged,
        "event partitions maintained"
    );
    Ok(())
}

/// An outbox event → deliveries for the tenant's matching webhook subscriptions.
async fn webhooks_fanout(ctx: Ctx, job: Job) -> Result<(), JobError> {
    let Some(tenant) = job.tenant_id else {
        return Ok(()); // platform events have no subscribers
    };
    let event_id = job
        .payload
        .get("event_id")
        .and_then(serde_json::Value::as_i64)
        .ok_or_else(|| JobError::Permanent("payload has no event_id".into()))?;
    let event_type = job
        .payload
        .get("type")
        .and_then(|t| t.as_str())
        .ok_or_else(|| JobError::Permanent("payload has no type".into()))?;
    let data = job.payload.get("payload").cloned().unwrap_or_default();
    commerce::webhooks::fanout(&ctx.db, tenant, event_id, event_type, &data)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    Ok(())
}

/// One webhook delivery attempt. HTTP failures are recorded on the delivery (it has its own
/// retry schedule); only database trouble retries the job.
async fn webhooks_deliver(
    ctx: Ctx,
    job: Job,
    webhooks: Option<commerce::webhooks::Webhooks>,
) -> Result<(), JobError> {
    let (tenant, delivery) = tenant_and(&job, "delivery_id")?;
    let attempt = job
        .payload
        .get("attempt")
        .and_then(serde_json::Value::as_i64)
        .and_then(|a| i32::try_from(a).ok())
        .ok_or_else(|| JobError::Permanent("payload has no attempt".into()))?;
    let window = job
        .payload
        .get("window")
        .and_then(|v| v.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .ok_or_else(|| JobError::Permanent("payload has no window".into()))?
        .with_timezone(&chrono::Utc);
    let hooks = webhooks.ok_or_else(|| JobError::Retry("SECRETS_KEY is not configured".into()))?;
    let outcome = commerce::webhooks::deliver(&ctx.db, &hooks, tenant, delivery, attempt, window)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    tracing::info!(%tenant, %delivery, attempt, ?outcome, "webhook delivery");
    Ok(())
}

async fn app_uninstalled(
    ctx: Ctx,
    job: Job,
    webhooks: Option<commerce::webhooks::Webhooks>,
) -> Result<(), JobError> {
    let hooks = webhooks.ok_or_else(|| JobError::Retry("SECRETS_KEY is not configured".into()))?;
    commerce::apps::installs::send_notice(&ctx.db, &hooks, &job.payload)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

/// One ad-platform delivery attempt (WP20). A retryable failure retries the job (queue
/// backoff); the delivery records every attempt and turns `dead` on the last one, and so
/// does the job (dead-letter).
async fn ad_deliver(
    ctx: Ctx,
    job: Job,
    ads: Option<commerce::adtracking::AdTracking>,
) -> Result<(), JobError> {
    use commerce::adtracking::{self, Outcome};
    let (tenant, delivery) = tenant_and(&job, "delivery_id")?;
    let last = job.attempts >= job.max_attempts;
    let result = match ads {
        Some(ads) => adtracking::deliver(&ctx.db, &ads, tenant, delivery, job.attempts, last)
            .await
            .map_err(|e| e.to_string()),
        None => Err("SECRETS_KEY is not configured".to_owned()),
    };
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(why) => {
            // The queue gives up after this attempt: the delivery must not stay open.
            if last
                && let Err(e) =
                    adtracking::give_up(&ctx.db, tenant, delivery, "the delivery job gave up").await
            {
                tracing::warn!(%delivery, error = %e, "recording a dead ad delivery failed");
            }
            return Err(JobError::Retry(why));
        }
    };
    tracing::info!(%tenant, %delivery, attempt = job.attempts, ?outcome, "ad delivery");
    match outcome {
        Outcome::Retry(why) => Err(JobError::Retry(why)),
        Outcome::Dead => Err(JobError::Permanent("ad delivery failed permanently".into())),
        _ => Ok(()),
    }
}

async fn heureka_report(
    ctx: Ctx,
    job: Job,
    heureka: Option<commerce::heureka::Heureka>,
) -> Result<(), JobError> {
    let (tenant, order) = tenant_and(&job, "order_id")?;
    let heureka = heureka.ok_or_else(|| JobError::Retry("SECRETS_KEY is not configured".into()))?;
    commerce::heureka::report(&ctx.db, &heureka, tenant, order)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

/// `order.refunded` → refund deliveries for the platforms that take refunds (WP20).
async fn ad_refund(ctx: Ctx, job: Job) -> Result<(), JobError> {
    let Some(tenant) = job.tenant_id else {
        return Ok(());
    };
    let event_id = job
        .payload
        .get("event_id")
        .and_then(serde_json::Value::as_i64)
        .ok_or_else(|| JobError::Permanent("payload has no event_id".into()))?;
    let data = job.payload.get("payload").cloned().unwrap_or_default();
    commerce::adtracking::capture_refund(&ctx.db, tenant, event_id, &data)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    Ok(())
}

/// Every 15 minutes: stuck assets, abandoned uploads, expired carts, stale indexes.
async fn ops_sweep(ctx: Ctx, _job: Job, storage: Storage, meili: Meili) -> Result<(), JobError> {
    let report = commerce::ops::sweep(&ctx.db, &storage, Some(&meili))
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    tracing::info!(?report, "sweep done");
    Ok(())
}

// ---------------------------------------------------------------------------------------
// WP12: invoices, documents, rates, tracking

fn wp12(f: Option<Fulfillment>) -> Result<Fulfillment, JobError> {
    f.ok_or_else(|| JobError::Retry("fulfillment integrations are not configured".into()))
}

fn payload_id(job: &Job, pointer: &str) -> Result<(Uuid, Uuid), JobError> {
    let tenant = job
        .tenant_id
        .ok_or_else(|| JobError::Permanent("job without tenant".into()))?;
    let id = job
        .payload
        .pointer(pointer)
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| JobError::Permanent(format!("payload has no {pointer}")))?;
    Ok((tenant, id))
}

/// `order.paid` / `order.shipped` → the order's invoice when its A17 scenario is due. A ČNB
/// rate that is not published yet retries (the order shows `invoice_delayed`).
async fn invoice_issue(ctx: Ctx, job: Job, f: Option<Fulfillment>) -> Result<(), JobError> {
    let (tenant, order) = payload_id(&job, "/payload/order_id")?;
    let f = wp12(f)?;
    match commerce::invoicing::issue(&ctx.db, &f.rates, tenant, order, chrono::Utc::now()).await {
        Ok(commerce::invoicing::Issued::RateUnavailable) => {
            // Waiting for ČNB is not a failure: a fresh job later, the order shows the delay.
            let now = chrono::Utc::now();
            queue::enqueue(
                &ctx.db,
                &commerce::invoicing::delayed_issue_job(tenant, order, now),
            )
            .await
            .map_err(|e| JobError::Retry(e.to_string()))?;
            tracing::info!(%tenant, %order, "invoice waits for the ČNB fixing");
            Ok(())
        }
        Ok(outcome) => {
            tracing::info!(%tenant, %order, ?outcome, "invoice issue");
            Ok(())
        }
        Err(e) => Err(JobError::Retry(e.to_string())),
    }
}

async fn invoice_render(
    ctx: Ctx,
    job: Job,
    f: Option<Fulfillment>,
    storage: Storage,
    urls: PublicUrls,
) -> Result<(), JobError> {
    let (tenant, id) = payload_id(&job, "/invoice_id")?;
    let f = wp12(f)?;
    commerce::invoicing::render(&ctx.db, &storage, &f.typst, &urls, tenant, id)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

/// Today's ČNB fixing (hourly; issuing fetches older dates on demand).
async fn invoice_rates(ctx: Ctx, _job: Job, f: Option<Fulfillment>) -> Result<(), JobError> {
    let f = wp12(f)?;
    let today = commerce::invoicing::prague::date(chrono::Utc::now());
    let fixing = commerce::invoicing::cnb::fetch(&f.rates.http, &f.rates.url, today)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    commerce::invoicing::cnb::store(&ctx.db, &fixing)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

async fn document_render(
    ctx: Ctx,
    job: Job,
    f: Option<Fulfillment>,
    storage: Storage,
) -> Result<(), JobError> {
    let (tenant, id) = payload_id(&job, "/document_id")?;
    let f = wp12(f)?;
    commerce::documents::render(&ctx.db, &storage, &f.typst, tenant, id)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}

async fn shipping_track(
    ctx: Ctx,
    _job: Job,
    f: Option<Fulfillment>,
    urls: PublicUrls,
) -> Result<(), JobError> {
    let Some(f) = f else { return Ok(()) };
    let polled = commerce::fulfillment::track_due(&ctx.db, &f.carriers, &urls, 200)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))?;
    if polled > 0 {
        tracing::info!(polled, "shipments tracked");
    }
    Ok(())
}

/// Backstop for a refund whose payout submission or finalization (credit note, email,
/// withdrawal completion) did not run inline.
async fn refund_finalize(
    ctx: Ctx,
    job: Job,
    f: Option<Fulfillment>,
    urls: PublicUrls,
) -> Result<(), JobError> {
    let (tenant, id) = payload_id(&job, "/refund_id")?;
    let f = wp12(f)?;
    commerce::refunds::resume(&ctx.db, &f.payments, &urls, tenant, id)
        .await
        .map_err(|e| JobError::Retry(e.to_string()))
}
