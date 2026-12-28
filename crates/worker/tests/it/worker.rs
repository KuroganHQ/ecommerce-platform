//! Runner, outbox dispatcher and cron leader against a real Postgres (spec §13, A14).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use chrono::{TimeZone, Utc};
use platform::queue::{self, NewJob};
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::watch;
use worker::runner::{self, Handlers, JobError, RunnerConfig};
use worker::{cron, outbox};

fn fast_config() -> RunnerConfig {
    let mut cfg = RunnerConfig::new("test".into(), 2);
    cfg.poll_interval = Duration::from_millis(20);
    cfg.heartbeat_every = Duration::from_millis(50);
    cfg.backoff_base = Duration::from_millis(10);
    cfg.backoff_cap = Duration::from_millis(20);
    cfg
}

/// Starts the runner in the background; the returned sender stops it.
fn start(
    runtime: &PgPool,
    handlers: Handlers,
    cfg: RunnerConfig,
) -> (watch::Sender<bool>, tokio::task::JoinHandle<()>) {
    let (stop, shutdown) = watch::channel(false);
    let task = tokio::spawn(runner::run_background_jobs(
        runtime.clone(),
        handlers,
        cfg,
        shutdown,
    ));
    (stop, task)
}

async fn wait_for_status(owner: &PgPool, id: i64, want: &str) -> (i32, Option<String>) {
    for _ in 0..500 {
        let (status, attempts, err): (String, i32, Option<String>) =
            sqlx::query_as("SELECT status, attempts, last_error FROM queue.jobs WHERE id = $1")
                .bind(id)
                .fetch_one(owner)
                .await
                .unwrap();
        if status == want {
            return (attempts, err);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("job {id} never reached {want}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn slow_media_does_not_occupy_mail_and_import_slots(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 6).await;
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let blocked = gate.clone();
    let started = Arc::new(tokio::sync::Notify::new());
    let notify = started.clone();
    let handlers = Handlers::default()
        .register(commerce::media::PROCESS_JOB, move |_, _| {
            let gate = blocked.clone();
            let notify = notify.clone();
            async move {
                notify.notify_one();
                let permit = gate.acquire().await.unwrap();
                permit.forget();
                Ok(())
            }
        })
        .register("mail.send", |_, _| async { Ok(()) })
        .register("data.import", |_, _| async { Ok(()) });
    // Older API processes still enqueue media on "default" during a rolling upgrade.
    // The queue must isolate them too, without dropping or consuming retry attempts.
    let mut media = Vec::new();
    for _ in 0..4 {
        media.push(
            queue::enqueue(
                &runtime,
                &NewJob::new(commerce::media::PROCESS_JOB, json!({})),
            )
            .await
            .unwrap(),
        );
    }
    let mail = queue::enqueue(&runtime, &NewJob::new("mail.send", json!({})))
        .await
        .unwrap();
    let import = queue::enqueue(&runtime, &NewJob::new("data.import", json!({})))
        .await
        .unwrap();
    let (stop, shutdown) = watch::channel(false);
    let task = tokio::spawn(runner::run_background_jobs(
        runtime,
        handlers,
        fast_config(),
        shutdown,
    ));
    let progress = tokio::time::timeout(Duration::from_secs(2), async {
        started.notified().await;
        wait_for_status(&db, mail, "done").await;
        wait_for_status(&db, import, "done").await;
    })
    .await;
    let running: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM queue.jobs WHERE kind = 'media.process' AND status = 'running'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    // Always unblock and join, including on a regression.
    gate.add_permits(media.len());
    for id in media {
        assert_eq!(wait_for_status(&db, id, "done").await, (1, None));
    }
    stop.send(true).unwrap();
    task.await.unwrap();
    assert!(progress.is_ok(), "mail and imports stalled behind media");
    assert_eq!(running, 1, "only one media job may hold a worker slot");
}

#[sqlx::test(migrations = "../../migrations")]
async fn flaky_handler_is_retried_until_it_succeeds(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let calls = Arc::new(AtomicU32::new(0));
    let seen = calls.clone();
    let handlers = Handlers::default().register("demo.flaky", move |_ctx, _job| {
        let calls = seen.clone();
        async move {
            if calls.fetch_add(1, Ordering::SeqCst) < 2 {
                Err(JobError::Retry("transient".into()))
            } else {
                Ok(())
            }
        }
    });
    let id = queue::enqueue(&runtime, &NewJob::new("demo.flaky", json!({})))
        .await
        .unwrap();

    let (stop, task) = start(&runtime, handlers, fast_config());
    let (attempts, err) = wait_for_status(&db, id, "done").await;
    stop.send(true).unwrap();
    task.await.unwrap();
    assert_eq!((attempts, err), (3, None));
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[sqlx::test(migrations = "../../migrations")]
async fn permanent_errors_panics_and_unknown_kinds(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let handlers = Handlers::default()
        .register("demo.bad", |_ctx, _job| async {
            Err(JobError::Permanent("invalid payload".into()))
        })
        .register("demo.panic", |_ctx, _job| async {
            panic!("handler bug");
        });
    let mut bad = NewJob::new("demo.bad", json!({}));
    bad.max_attempts = 5;
    let bad = queue::enqueue(&runtime, &bad).await.unwrap();
    let mut panics = NewJob::new("demo.panic", json!({}));
    panics.max_attempts = 2;
    let panics = queue::enqueue(&runtime, &panics).await.unwrap();
    let mut unknown = NewJob::new("demo.unknown", json!({}));
    unknown.max_attempts = 2;
    let unknown = queue::enqueue(&runtime, &unknown).await.unwrap();

    let (stop, task) = start(&runtime, handlers, fast_config());
    let bad = wait_for_status(&db, bad, "dead").await;
    let panics = wait_for_status(&db, panics, "dead").await;
    let unknown = wait_for_status(&db, unknown, "dead").await;
    stop.send(true).unwrap();
    task.await.unwrap();

    assert_eq!(bad, (1, Some("invalid payload".into())));
    assert_eq!(panics, (2, Some("handler panicked".into())));
    assert_eq!(
        unknown,
        (2, Some("no handler for job kind demo.unknown".into()))
    );
}

/// A worker that stalls past its lease loses the job to another worker and must not
/// complete it afterwards (fencing), even though its handler eventually returns Ok.
#[sqlx::test(migrations = "../../migrations")]
async fn runner_abandons_a_job_whose_lease_was_taken_over(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let started = Arc::new(tokio::sync::Notify::new());
    let notify = started.clone();
    let handlers = Handlers::default().register("demo.slow", move |_ctx, _job| {
        let started = notify.clone();
        async move {
            started.notify_one();
            tokio::time::sleep(Duration::from_secs(30)).await;
            Ok(())
        }
    });
    let id = queue::enqueue(&runtime, &NewJob::new("demo.slow", json!({})))
        .await
        .unwrap();
    let mut cfg = fast_config();
    cfg.concurrency = 1;
    let (stop, task) = start(&runtime, handlers, cfg);
    started.notified().await;

    // The lease runs out and another worker reclaims the job.
    sqlx::query("UPDATE queue.jobs SET locked_until = now() - interval '1 second' WHERE id = $1")
        .bind(id)
        .execute(&db)
        .await
        .unwrap();
    let other = queue::claim(
        &runtime,
        "other",
        &["default".into()],
        1,
        Duration::from_secs(60),
    )
    .await
    .unwrap()
    .pop()
    .unwrap();
    assert_eq!(other.id, id);

    // The runner's next heartbeat notices, aborts the handler and leaves the job alone.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let owner: Option<String> =
        sqlx::query_scalar("SELECT lease_owner FROM queue.jobs WHERE id = $1")
            .bind(id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(owner.as_deref(), Some("other"));
    assert!(queue::complete(&runtime, &other).await.unwrap());
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("runner stops promptly")
        .unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn outbox_fans_out_once_and_atomically(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let (tenant, _) = testkit::tenant(&runtime, "alpha").await;
    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    for n in 0..3 {
        queue::publish(&mut *tx, "demo.happened", &json!({ "n": n }))
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();

    // A dispatch that rolls back leaves no jobs and no dispatched events.
    let mut tx = runtime.begin().await.unwrap();
    let events = queue::claim_outbox(&mut *tx, 10).await.unwrap();
    assert_eq!(events.len(), 3);
    queue::enqueue(&mut *tx, &NewJob::new("events.log", json!({})))
        .await
        .unwrap();
    queue::mark_dispatched(&mut *tx, &[events[0].id])
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let (jobs, pending): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM queue.jobs), (SELECT count(*) FROM queue.outbox WHERE dispatched_at IS NULL)",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!((jobs, pending), (0, 3));

    // Two dispatchers racing: every event is dispatched exactly once.
    let (a, b) = tokio::join!(
        outbox::dispatch_batch(&runtime),
        outbox::dispatch_batch(&runtime)
    );
    assert_eq!(a.unwrap() + b.unwrap(), 3);
    assert_eq!(outbox::dispatch_batch(&runtime).await.unwrap(), 0);

    let rows: Vec<(String, Option<uuid::Uuid>, String)> = sqlx::query_as(
        "SELECT kind, tenant_id, idempotency_key FROM queue.jobs ORDER BY idempotency_key",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(rows.len(), 3);
    for (kind, job_tenant, key) in &rows {
        assert_eq!(kind, "events.log");
        assert_eq!(*job_tenant, Some(tenant));
        assert!(
            key.starts_with("outbox:") && key.ends_with(":events.log"),
            "{key}"
        );
    }
    let pending: i64 =
        sqlx::query_scalar("SELECT count(*) FROM queue.outbox WHERE dispatched_at IS NULL")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(pending, 0);
}

/// Catalog, price and stock events become one debounced search job per product (§11.1).
#[sqlx::test(migrations = "../../migrations")]
async fn outbox_versions_search_indexing_per_product(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let (tenant, _) = testkit::tenant(&runtime, "alpha").await;
    let product = testkit::catalog::product(&runtime, tenant, "TS", 2).await;
    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    let adj = commerce::inventory::Adjustment {
        delta: Some(3),
        on_hand: None,
        note: None,
    };
    commerce::inventory::adjust(&mut tx, "t", product.variants[1].id, "r1", &adj)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let payload: serde_json::Value =
        sqlx::query_scalar("SELECT payload FROM queue.outbox WHERE type = 'inventory.changed'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(payload["product_id"], json!(product.id));

    // product.created + inventory.changed in one dispatch batch → one versioned job.
    while outbox::dispatch_batch(&runtime).await.unwrap() > 0 {}
    let jobs: Vec<(serde_json::Value, Option<uuid::Uuid>, bool)> = sqlx::query_as(
        "SELECT payload, tenant_id, run_at > now() FROM queue.jobs
         WHERE kind = 'search.index_product'",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_eq!(jobs[0].0["product_id"], json!(product.id));
    assert!(commerce::search::job_version(&jobs[0].0).is_some());
    assert_eq!(jobs[0].1, Some(tenant));
    assert!(jobs[0].2, "runs after the delay");
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_one_cron_leader_and_one_job_per_slot(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let mut leader = cron::try_lead(&runtime)
        .await
        .unwrap()
        .expect("first leads");
    assert!(cron::try_lead(&runtime).await.unwrap().is_none());

    let t = Utc.with_ymd_and_hms(2026, 9, 25, 10, 15, 0).unwrap();
    cron::enqueue_due(&mut leader, cron::SCHEDULES, t)
        .await
        .unwrap();
    // Same hour again (e.g. a second leader after a network split): no duplicate.
    cron::enqueue_due(
        &mut leader,
        cron::SCHEDULES,
        t + chrono::Duration::minutes(30),
    )
    .await
    .unwrap();
    cron::enqueue_due(&mut leader, cron::SCHEDULES, t + chrono::Duration::hours(1))
        .await
        .unwrap();
    let keys: Vec<String> = sqlx::query_scalar(
        "SELECT idempotency_key FROM queue.jobs
         WHERE kind IN ('maintenance.cleanup', 'feeds.export_all') ORDER BY id",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    // The minutely payment-timeout scan got one job per distinct minute.
    let expiries: i64 =
        sqlx::query_scalar("SELECT count(*) FROM queue.jobs WHERE kind = 'payments.expire'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(expiries, 3);
    let slot = t.timestamp() / 3600;
    assert_eq!(
        keys,
        vec![
            format!("cron:maintenance.cleanup:{slot}"),
            format!("cron:feeds.export_all:{slot}"),
            format!("cron:maintenance.cleanup:{}", slot + 1),
            format!("cron:feeds.export_all:{}", slot + 1),
        ]
    );

    // When the leader's connection goes away, another worker takes over.
    sqlx::Connection::close(leader).await.unwrap();
    assert!(cron::try_lead(&runtime).await.unwrap().is_some());
}

#[sqlx::test(migrations = "../../migrations")]
async fn cleanup_job_runs_end_to_end(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    sqlx::query(
        "INSERT INTO platform.sns_messages (topic_arn, message_id, received_at) VALUES
         ('arn:aws:sns:eu-central-1:123456789012:ses', 'old', now() - interval '25 hours'),
         ('arn:aws:sns:eu-central-1:123456789012:ses', 'fresh', now() - interval '23 hours')",
    )
    .execute(&db)
    .await
    .unwrap();
    let id = queue::enqueue(&runtime, &NewJob::new("maintenance.cleanup", json!({})))
        .await
        .unwrap();
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            worker::handlers::Extra::disabled().unwrap(),
        ),
        fast_config(),
    );
    let (attempts, _) = wait_for_status(&db, id, "done").await;
    stop.send(true).unwrap();
    task.await.unwrap();
    assert_eq!(attempts, 1);
    let kept: Vec<String> = sqlx::query_scalar("SELECT message_id FROM platform.sns_messages")
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(kept, ["fresh"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn media_jobs_process_and_purge_assets(db: PgPool) {
    use commerce::media::{self, AssetStatus, NewUpload};
    use image::ImageEncoder;
    use object_store::{ObjectStoreExt, PutPayload, path::Path};

    let runtime = testkit::runtime_pool(&db, 4).await;
    let storage = testkit::memory_storage();
    let (tenant, _) = testkit::tenant(&runtime, "shop").await;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &[200u8; 3 * 50 * 40],
            50,
            40,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();

    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    let input = NewUpload {
        filename: None,
        content_type: "image/png".into(),
        size: png.len() as u64,
    };
    let up = media::create_upload(&mut tx, &storage, "u1", &input)
        .await
        .unwrap();
    let key = Path::from(format!("uploads/{tenant}/{}", up.asset.id));
    storage
        .private
        .put(&key, PutPayload::from(png))
        .await
        .unwrap();
    media::complete(&mut tx, &storage, "u1", up.asset.id)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let job_id = |kind: &'static str| {
        let db = db.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT max(id) FROM queue.jobs WHERE kind = $1")
                .bind(kind)
                .fetch_one(&db)
                .await
                .unwrap()
        }
    };
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            storage.clone(),
            testkit::dead_meili(),
            None,
            None,
            worker::handlers::Extra::disabled().unwrap(),
        ),
        fast_config(),
    );
    wait_for_status(&db, job_id(media::PROCESS_JOB).await, "done").await;

    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    let asset = media::get(&mut tx, &storage, up.asset.id).await.unwrap();
    assert_eq!(asset.status, AssetStatus::Ready);
    assert_eq!(asset.variants.len(), 3);
    media::delete(&mut tx, &storage, "u1", up.asset.id)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    wait_for_status(&db, job_id(media::PURGE_JOB).await, "done").await;
    stop.send(true).unwrap();
    task.await.unwrap();
    assert!(storage.private.head(&key).await.is_err());
    let original = Path::from(format!("originals/{tenant}/{}", up.asset.id));
    assert!(storage.private.head(&original).await.is_err());
    for v in &asset.variants {
        assert!(
            storage
                .public
                .head(&Path::from(v.key.as_str()))
                .await
                .is_err()
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn media_job_failing_every_attempt_marks_the_asset_failed(db: PgPool) {
    use commerce::media::{self, AssetStatus, NewUpload};
    use image::ImageEncoder;
    use object_store::{ObjectStoreExt, PutPayload, path::Path};

    let runtime = testkit::runtime_pool(&db, 4).await;
    let storage = testkit::memory_storage();
    let (tenant, _) = testkit::tenant(&runtime, "shop").await;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&[10u8; 3 * 8 * 8], 8, 8, image::ExtendedColorType::Rgb8)
        .unwrap();
    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    let input = NewUpload {
        filename: None,
        content_type: "image/png".into(),
        size: png.len() as u64,
    };
    let up = media::create_upload(&mut tx, &storage, "u1", &input)
        .await
        .unwrap();
    let key = Path::from(format!("uploads/{tenant}/{}", up.asset.id));
    storage
        .private
        .put(&key, PutPayload::from(png))
        .await
        .unwrap();
    media::complete(&mut tx, &storage, "u1", up.asset.id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    // The original vanishes: every attempt fails with a storage error.
    let original = Path::from(format!("originals/{tenant}/{}", up.asset.id));
    storage.private.delete(&original).await.unwrap();

    let id: i64 = sqlx::query_scalar("SELECT id FROM queue.jobs WHERE kind = $1")
        .bind(media::PROCESS_JOB)
        .fetch_one(&db)
        .await
        .unwrap();
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            storage.clone(),
            testkit::dead_meili(),
            None,
            None,
            worker::handlers::Extra::disabled().unwrap(),
        ),
        fast_config(),
    );
    let (attempts, _) = wait_for_status(&db, id, "dead").await;
    stop.send(true).unwrap();
    task.await.unwrap();
    assert_eq!(attempts, 5);
    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    let asset = media::get(&mut tx, &storage, up.asset.id).await.unwrap();
    assert_eq!(asset.status, AssetStatus::Failed);
    assert!(asset.error.unwrap().contains("upload the image again"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn scheduled_sale_start_publishes_price_changed(db: PgPool) {
    use commerce::money::Currency;
    use commerce::promotions::sales::{self, SaleDiscount, SaleInput, SaleTargets};

    let runtime = testkit::runtime_pool(&db, 4).await;
    let (tenant, _) = testkit::tenant(&runtime, "shop").await;
    let product = testkit::catalog::product(&runtime, tenant, "T", 1).await;
    let list = testkit::pricing::price_list(&runtime, tenant, "cz", Currency::Czk).await;
    let variant = product.variants[0].id;
    testkit::pricing::set_prices(&runtime, tenant, list.id, &[(variant, 10_000)]).await;
    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    sales::create(
        &mut tx,
        "u",
        &SaleInput {
            name: "Soon".into(),
            discount: SaleDiscount::Percent { basis_points: 1000 },
            starts_at: Some(Utc::now() + chrono::Duration::milliseconds(500)),
            ends_at: None,
            targets: SaleTargets {
                all: true,
                ..SaleTargets::default()
            },
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            worker::handlers::Extra::disabled().unwrap(),
        ),
        fast_config(),
    );
    let mut found = None;
    for _ in 0..250 {
        found = sqlx::query_scalar::<_, serde_json::Value>(
            "SELECT payload FROM queue.outbox
             WHERE tenant_id = $1 AND type = 'price.changed' AND payload->>'cause' = 'sale'",
        )
        .bind(tenant)
        .fetch_optional(&db)
        .await
        .unwrap();
        if found.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    stop.send(true).unwrap();
    task.await.unwrap();
    let event = found.expect("no price.changed for the sale start");
    assert_eq!(event["before_minor"], 10_000);
    assert_eq!(event["after_minor"], 9_000);
    assert_eq!(event["variant_id"], variant.to_string());
}

async fn wait_for_email(runtime: &PgPool, tenant: uuid::Uuid, want: &str) {
    for _ in 0..500 {
        let mut tx = platform::db::tenant_tx(runtime, tenant).await.unwrap();
        let status: Option<String> = sqlx::query_scalar(
            "SELECT status FROM email_messages ORDER BY created_at DESC LIMIT 1",
        )
        .fetch_optional(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        if status.as_deref() == Some(want) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no email reached {want}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn mail_jobs_deliver_and_retry_an_uncertain_transactional_send(db: PgPool) {
    use commerce::notifications::{self, Brand, Email, Template, brand::Colors};
    use testkit::smtp::{FakeSmtp, Mode};

    let runtime = testkit::runtime_pool(&db, 4).await;
    let (tenant, _) = testkit::tenant(&runtime, "mailer").await;
    let smtp = FakeSmtp::start(Mode::DropAfterData).await;
    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    notifications::enqueue(
        &mut tx,
        &Brand {
            shop_name: "Mailer".into(),
            shop_url: "http://mailer.localhost".into(),
            colors: Colors::default(),
            ..Brand::default()
        },
        Email {
            template: Template::PasswordChanged,
            stream: platform::mail::Stream::Transactional,
            to: "jana@example.test",
            locale: "sk",
            vars: json!({"url": "http://checkout.mailer.localhost/account"}),
            idempotency_key: "t1".into(),
            sensitive: false,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            Some(smtp.mailer()),
            None,
            worker::handlers::Extra::disabled().unwrap(),
        ),
        // The retry must not run before the server is switched to accepting below (under a
        // loaded test run a 10 ms backoff raced the switch and the retry was dropped too).
        RunnerConfig {
            backoff_base: Duration::from_millis(500),
            backoff_cap: Duration::from_millis(1000),
            ..fast_config()
        },
    );
    // The first send dies after DATA (uncertain); the one retry then meets a working server.
    wait_for_email(&runtime, tenant, "uncertain").await;
    smtp.set_mode(Mode::Accept);
    wait_for_email(&runtime, tenant, "accepted").await;
    stop.send(true).unwrap();
    task.await.unwrap();
    let raw = smtp.received();
    assert_eq!(raw.len(), 1);
    assert!(raw[0].contains("To: jana@example.test"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_invitation_email_leaves_through_the_outbox(db: PgPool) {
    use testkit::smtp::{FakeSmtp, Mode};

    // The auth service's internal invite endpoint, returning a link instead of mailing it.
    let bodies = Arc::new(tokio::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let seen = bodies.clone();
    let app = axum::Router::new().route(
        "/internal/users/invite",
        axum::routing::post(move |axum::Json(body): axum::Json<serde_json::Value>| {
            let seen = seen.clone();
            async move {
                seen.lock().await.push(body);
                axum::Json(
                    json!({"url": "http://auth.localhost/api/auth/magic-link/verify?token=abc"}),
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let auth =
        platform::auth_service::AuthService::new(base.parse().unwrap(), "t".repeat(32)).unwrap();

    let runtime = testkit::runtime_pool(&db, 4).await;
    let (tenant, _) = testkit::tenant(&runtime, "invites").await;
    testkit::staff(&runtime, tenant, "new-user", "staff").await;
    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    let member: uuid::Uuid = sqlx::query_scalar("SELECT id FROM staff_members")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    queue::publish(
        &mut *tx,
        commerce::staff::INVITED_EVENT,
        &json!({"member_id": member, "callback_url": "http://admin.localhost:8080"}),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let smtp = FakeSmtp::start(Mode::Accept).await;
    assert_eq!(outbox::dispatch_batch(&runtime).await.unwrap(), 1);
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            Some(smtp.mailer()),
            Some(auth),
            worker::handlers::Extra::disabled().unwrap(),
        ),
        fast_config(),
    );
    wait_for_email(&runtime, tenant, "accepted").await;
    stop.send(true).unwrap();
    task.await.unwrap();
    let requests = bodies.lock().await.clone();
    assert_eq!(
        requests,
        vec![
            json!({"email": "new-user@example.test", "callback_url": "http://admin.localhost:8080", "deliver": false})
        ]
    );
    let raw = smtp.received();
    assert_eq!(raw.len(), 1);
    assert!(raw[0].contains("To: new-user@example.test"));
    assert!(
        raw[0].contains("magic-link/verify?token=3Dabc"),
        "quoted-printable: {}",
        raw[0]
    );
}

/// Catalog and content events purge the edge (tags for product changes, the tenant for
/// structural ones) and queue one debounced export-feed regeneration (WP13a, A2).
#[sqlx::test(migrations = "../../migrations")]
async fn catalog_events_purge_the_edge_and_debounce_feed_exports(db: PgPool) {
    use axum::routing::post;
    use tokio::sync::Mutex;

    let runtime = testkit::runtime_pool(&db, 4).await;
    let (tenant, _) = testkit::tenant(&runtime, "alpha").await;
    let product = testkit::catalog::product(&runtime, tenant, "TS", 1).await;
    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    queue::publish(
        &mut *tx,
        "price.changed",
        &json!({ "product_id": product.id }),
    )
    .await
    .unwrap();
    queue::publish(
        &mut *tx,
        "page.changed",
        &json!({ "page_id": uuid::Uuid::now_v7() }),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    while outbox::dispatch_batch(&runtime).await.unwrap() > 0 {}
    let kinds: Vec<(String, i64)> = sqlx::query_as(
        "SELECT kind, count(*) FROM queue.jobs WHERE kind IN ('edge.purge', 'feeds.export')
         GROUP BY kind ORDER BY kind",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    // product.created (from the fixture) + price.changed + page.changed purge; both product
    // events share one export job.
    assert_eq!(
        kinds,
        vec![("edge.purge".to_owned(), 3), ("feeds.export".to_owned(), 1)]
    );

    // The purge jobs reach the edge with the right selectors.
    let seen: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
    let sink = seen.clone();
    let app = axum::Router::new().route(
        "/_edge/purge",
        post(move |axum::Json(body): axum::Json<serde_json::Value>| {
            let sink = sink.clone();
            async move {
                sink.lock().await.push(body);
                "{}"
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/_edge/purge", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut extra = worker::handlers::Extra::disabled().unwrap();
    extra.edge = platform::edge::EdgePurge::new(
        Some(url.parse().unwrap()),
        "edge-purge-token-0123456789".into(),
    );
    // Only the purge jobs run here (the export job waits for its debounce window).
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            extra,
        ),
        fast_config(),
    );
    for _ in 0..200 {
        if seen.lock().await.len() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    stop.send(true).unwrap();
    task.await.unwrap();
    let bodies = seen.lock().await.clone();
    assert!(
        bodies
            .contains(&json!({ "tenant_id": tenant, "tags": [format!("product:{}", product.id)] })),
        "{bodies:?}"
    );
    assert!(
        bodies.contains(&json!({ "tenant_id": tenant })),
        "{bodies:?}"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn recommendations_rollup_reindexes_changed_popularity(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "reco-job").await;
    for _ in 0..3 {
        testkit::storefront::raw_order(&runtime, &shop, shop.cz, "CZK", 12_900, 2, "confirmed")
            .await;
    }
    let mut job = NewJob::new("recommendations.rollup", json!({ "backfill": true }));
    job.tenant_id = Some(shop.tenant);
    let id = queue::enqueue(&runtime, &job).await.unwrap();
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            worker::handlers::Extra::disabled().unwrap(),
        ),
        fast_config(),
    );
    wait_for_status(&db, id, "done").await;
    stop.send(true).unwrap();
    task.await.unwrap();
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    let popularity: i32 =
        sqlx::query_scalar("SELECT popularity FROM product_popularity WHERE product_id = $1")
            .bind(shop.product)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    tx.commit().await.unwrap();
    assert!(popularity > 0);
    let reindex: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM queue.jobs
         WHERE kind = 'search.index_product' AND payload->>'product_id' = $1::text",
    )
    .bind(shop.product)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(reindex, 1);
}

type Seen = Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>>;

/// WP23: `themes.build` hands the revision to the builder with its service token; a builder
/// that refuses the request (4xx) kills the job at once.
#[sqlx::test(migrations = "../../migrations")]
async fn theme_builds_are_handed_to_the_builder(db: PgPool) {
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};

    let runtime = testkit::runtime_pool(&db, 4).await;
    let (tenant, _) = testkit::tenant(&runtime, "alpha").await;
    let seen = Seen::default();
    let app = axum::Router::new()
        .route(
            "/builds",
            axum::routing::post(
                |State(seen): State<Seen>,
                 headers: HeaderMap,
                 axum::Json(body): axum::Json<serde_json::Value>| async move {
                    let auth = headers["authorization"].to_str().unwrap().to_owned();
                    let refused = body["revision_id"] == "0192f000-0000-7000-8000-000000000002";
                    seen.lock().unwrap().push((auth, body));
                    if refused {
                        StatusCode::BAD_REQUEST
                    } else {
                        StatusCode::ACCEPTED
                    }
                },
            ),
        )
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url: reqwest::Url = format!("http://{}/", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let mut ids = Vec::new();
    for revision in [
        "0192f000-0000-7000-8000-000000000001",
        "0192f000-0000-7000-8000-000000000002",
    ] {
        let mut job = NewJob::new(
            commerce::themes::BUILD_JOB,
            json!({ "revision_id": revision, "stage": "full" }),
        );
        job.tenant_id = Some(tenant);
        job.max_attempts = 2;
        ids.push(queue::enqueue(&runtime, &job).await.unwrap());
    }
    let mut extra = worker::handlers::Extra::disabled().unwrap();
    extra.theme_builder = Some(worker::handlers::ThemeBuilder {
        url,
        token: "builder-token-0123456789abcdef0123456789".into(),
        http: reqwest::Client::new(),
    });
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            extra,
        ),
        fast_config(),
    );
    wait_for_status(&db, ids[0], "done").await;
    let (attempts, err) = wait_for_status(&db, ids[1], "dead").await;
    stop.send(true).unwrap();
    task.await.unwrap();
    assert_eq!(attempts, 1, "a refusal is not retried");
    assert!(err.unwrap().contains("400"));
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0].0, "Bearer builder-token-0123456789abcdef0123456789");
    assert_eq!(seen[0].1["tenant_id"], tenant.to_string());
    assert_eq!(seen[0].1["stage"], "full");
}

#[sqlx::test(migrations = "../../migrations")]
async fn review_changes_queue_and_run_summary_jobs(db: PgPool) {
    use commerce::ai::settings::{self, AiSettingsChange};

    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "summaries").await;
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    for rating in [5, 4, 5, 4, 5] {
        sqlx::query(
            "INSERT INTO reviews (tenant_id, product_id, customer_name, rating, body, verified,
                                  locale, status, published_at)
             VALUES ($1, $2, 'Jana', $3, 'Sedí.', true, 'cs', 'published', now())",
        )
        .bind(shop.tenant)
        .bind(shop.product)
        .bind(rating)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    settings::put(
        &mut tx,
        "owner",
        &AiSettingsChange {
            review_summaries: Some(true),
            alt_texts: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    for _ in 0..2 {
        queue::publish(
            &mut *tx,
            "review.changed",
            &json!({ "product_id": shop.product }),
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    while outbox::dispatch_batch(&runtime).await.unwrap() > 0 {}
    let jobs: Vec<(serde_json::Value, i32, bool)> = sqlx::query_as(
        "SELECT payload, max_attempts, run_at > now() FROM queue.jobs
         WHERE kind = 'ai.review_summary' ORDER BY id",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(jobs, vec![(json!({ "product_id": shop.product }), 3, true)]);

    let backfill: i64 =
        sqlx::query_scalar("SELECT id FROM queue.jobs WHERE kind = 'ai.review_summary_backfill'")
            .fetch_one(&db)
            .await
            .unwrap();
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            worker::handlers::Extra::disabled().unwrap(),
        ),
        fast_config(),
    );
    wait_for_status(&db, backfill, "done").await;
    stop.send(true).unwrap();
    task.await.unwrap();
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    let locales: Vec<String> =
        sqlx::query_scalar("SELECT locale FROM review_summaries ORDER BY locale")
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    assert_eq!(locales, ["cs", "sk"]);
    drop(tx);
    while outbox::dispatch_batch(&runtime).await.unwrap() > 0 {}
    let purges: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM queue.jobs WHERE kind = 'edge.purge'
         AND payload->>'type' IN ('ai_settings.changed', 'review_summary.changed')",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(purges, 2, "the switch and the new summary");
}

async fn switch_review_summaries(runtime: &PgPool, tenant: uuid::Uuid, on: bool) {
    use commerce::ai::settings::{self, AiSettingsChange};

    let mut tx = platform::db::tenant_tx(runtime, tenant).await.unwrap();
    settings::put(
        &mut tx,
        "owner",
        &AiSettingsChange {
            review_summaries: Some(on),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

async fn drain(db: &PgPool, runtime: &PgPool, tenant: uuid::Uuid) {
    for _ in 0..500 {
        let dispatched = outbox::dispatch_batch(runtime).await.unwrap();
        let waiting: i64 = sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM queue.jobs WHERE tenant_id = $1
                       AND status IN ('queued', 'running') AND run_at <= now())
                  + (SELECT count(*) FROM queue.outbox WHERE tenant_id = $1
                       AND dispatched_at IS NULL)",
        )
        .bind(tenant)
        .fetch_one(db)
        .await
        .unwrap();
        if dispatched == 0 && waiting == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("tenant {tenant} still has work after 10 s");
}

async fn verified_reviews(runtime: &PgPool, tenant: uuid::Uuid, product: uuid::Uuid, n: usize) {
    let mut tx = platform::db::tenant_tx(runtime, tenant).await.unwrap();
    for _ in 0..n {
        sqlx::query(
            "INSERT INTO reviews (tenant_id, product_id, customer_name, rating, body, verified,
                                  locale, status, published_at)
             VALUES ($1, $2, 'Jana', 5, 'Sedí.', true, 'cs', 'published', now())",
        )
        .bind(tenant)
        .bind(product)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
}

async fn summary_calls(runtime: &PgPool, tenant: uuid::Uuid) -> i64 {
    let mut tx = platform::db::tenant_tx(runtime, tenant).await.unwrap();
    sqlx::query_scalar("SELECT count(*) FROM ai_usage WHERE feature = 'review_summary'")
        .fetch_one(&mut *tx)
        .await
        .unwrap()
}

async fn summarized(runtime: &PgPool, tenant: uuid::Uuid) -> (Vec<(uuid::Uuid, String)>, i64) {
    let mut tx = platform::db::tenant_tx(runtime, tenant).await.unwrap();
    let rows = sqlx::query_as(
        "SELECT product_id, locale FROM review_summaries ORDER BY product_id, locale",
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    drop(tx);
    (rows, summary_calls(runtime, tenant).await)
}

#[sqlx::test(migrations = "../../migrations")]
async fn re_enabling_review_summaries_summarizes_every_qualifying_product(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 6).await;
    let shop = testkit::storefront::shop(&runtime, "re-enable").await;
    let second = testkit::catalog::product(&runtime, shop.tenant, "B", 1)
        .await
        .id;
    let mut products = vec![shop.product, second];
    products.sort();
    for product in &products {
        verified_reviews(&runtime, shop.tenant, *product, 5).await;
    }

    switch_review_summaries(&runtime, shop.tenant, true).await;
    switch_review_summaries(&runtime, shop.tenant, false).await;
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            worker::handlers::Extra::disabled().unwrap(),
        ),
        fast_config(),
    );
    drain(&db, &runtime, shop.tenant).await;
    assert_eq!(
        summarized(&runtime, shop.tenant).await,
        (vec![], 0),
        "the backfill ran while the switch was off"
    );

    switch_review_summaries(&runtime, shop.tenant, true).await;
    drain(&db, &runtime, shop.tenant).await;
    let every_product: Vec<(uuid::Uuid, String)> = products
        .iter()
        .flat_map(|p| [(*p, "cs".to_owned()), (*p, "sk".to_owned())])
        .collect();
    assert_eq!(
        summarized(&runtime, shop.tenant).await,
        (every_product.clone(), 2),
        "the re-enable summarizes each product once"
    );

    for on in [false, true, false, true] {
        switch_review_summaries(&runtime, shop.tenant, on).await;
    }
    drain(&db, &runtime, shop.tenant).await;
    stop.send(true).unwrap();
    task.await.unwrap();
    assert_eq!(
        summarized(&runtime, shop.tenant).await,
        (every_product, 2),
        "toggling with current summaries calls no model"
    );
    let (per_product, backfills): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE kind = 'ai.review_summary'),
                count(*) FILTER (WHERE kind = 'ai.review_summary_backfill')
         FROM queue.jobs WHERE tenant_id = $1",
    )
    .bind(shop.tenant)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(per_product, 0, "toggles queue no per-product job");
    assert!(
        backfills <= 4,
        "one backfill per switch-on at most: {backfills}"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_job_that_reads_the_switch_before_the_re_enable_commits_is_covered(db: PgPool) {
    use commerce::ai::settings::{self, AiSettingsChange};
    use commerce::storefront::{self, PublicUrls};

    let runtime = testkit::runtime_pool(&db, 6).await;
    let shop = testkit::storefront::shop(&runtime, "re-enable-race").await;
    verified_reviews(&runtime, shop.tenant, shop.product, 5).await;
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            worker::handlers::Extra::disabled().unwrap(),
        ),
        fast_config(),
    );
    switch_review_summaries(&runtime, shop.tenant, true).await;
    drain(&db, &runtime, shop.tenant).await;
    switch_review_summaries(&runtime, shop.tenant, false).await;
    verified_reviews(&runtime, shop.tenant, shop.product, 1).await;
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    queue::publish(
        &mut *tx,
        "review.changed",
        &json!({ "product_id": shop.product }),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    drain(&db, &runtime, shop.tenant).await;

    let mut re_enable = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    settings::put(
        &mut re_enable,
        "owner",
        &AiSettingsChange {
            review_summaries: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let debounced: i64 = sqlx::query_scalar(
        "UPDATE queue.jobs SET run_at = now()
         WHERE tenant_id = $1 AND kind = 'ai.review_summary' RETURNING id",
    )
    .bind(shop.tenant)
    .fetch_one(&db)
    .await
    .unwrap();
    wait_for_status(&db, debounced, "done").await;
    assert_eq!(
        summary_calls(&runtime, shop.tenant).await,
        1,
        "the debounced job read the switch off"
    );
    re_enable.commit().await.unwrap();
    drain(&db, &runtime, shop.tenant).await;
    stop.send(true).unwrap();
    task.await.unwrap();

    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    let ctx = storefront::context(&mut tx, &PublicUrls::default(), shop.cz, None, Utc::now())
        .await
        .unwrap();
    let shown = commerce::reviews::for_product(&mut tx, &ctx, shop.product)
        .await
        .unwrap()
        .ai_summary
        .map(|s| s.review_count);
    drop(tx);
    assert_eq!(
        (shown, summary_calls(&runtime, shop.tenant).await),
        (Some(6), 2),
        "the re-enable summarizes the review added while off"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn toggles_while_a_backfill_pass_runs_end_with_current_summaries(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 6).await;
    let shop = testkit::storefront::shop(&runtime, "busy-backfill").await;
    let second = testkit::catalog::product(&runtime, shop.tenant, "B", 1)
        .await
        .id;
    let mut products = vec![shop.product, second];
    products.sort();
    for product in &products {
        verified_reviews(&runtime, shop.tenant, *product, 5).await;
    }
    let mut pass = db.acquire().await.unwrap();
    sqlx::query("SELECT pg_advisory_lock(hashtextextended('review_summary_backfill:' || $1, 0))")
        .bind(shop.tenant.to_string())
        .execute(&mut *pass)
        .await
        .unwrap();
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            worker::handlers::Extra::disabled().unwrap(),
        ),
        fast_config(),
    );

    switch_review_summaries(&runtime, shop.tenant, true).await;
    while outbox::dispatch_batch(&runtime).await.unwrap() > 0 {}
    let first: i64 = sqlx::query_scalar(
        "SELECT id FROM queue.jobs WHERE tenant_id = $1 AND kind = 'ai.review_summary_backfill'",
    )
    .bind(shop.tenant)
    .fetch_one(&db)
    .await
    .unwrap();
    wait_for_status(&db, first, "running").await;
    switch_review_summaries(&runtime, shop.tenant, false).await;
    switch_review_summaries(&runtime, shop.tenant, true).await;
    while outbox::dispatch_batch(&runtime).await.unwrap() > 0 {}
    wait_for_status(&db, first, "done").await;
    assert_eq!(
        summary_calls(&runtime, shop.tenant).await,
        0,
        "the superseded pass gave up without the lock"
    );

    sqlx::query("SELECT pg_advisory_unlock(hashtextextended('review_summary_backfill:' || $1, 0))")
        .bind(shop.tenant.to_string())
        .execute(&mut *pass)
        .await
        .unwrap();
    drain(&db, &runtime, shop.tenant).await;
    stop.send(true).unwrap();
    task.await.unwrap();
    let every_product: Vec<(uuid::Uuid, String)> = products
        .iter()
        .flat_map(|p| [(*p, "cs".to_owned()), (*p, "sk".to_owned())])
        .collect();
    assert_eq!(
        summarized(&runtime, shop.tenant).await,
        (every_product, 2),
        "the last switch-on summarizes each product once"
    );
}

#[derive(Clone, Copy)]
enum Fails {
    Call,
    Store,
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_product_whose_summary_call_fails_transiently_is_retried_alone(db: PgPool) {
    failing_product_is_retried_alone(db, Fails::Call).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_product_whose_summary_store_fails_is_retried_alone(db: PgPool) {
    failing_product_is_retried_alone(db, Fails::Store).await;
}

async fn failing_product_is_retried_alone(db: PgPool, fails: Fails) {
    use axum::http::StatusCode;
    use axum::response::{IntoResponse, Response};
    use commerce::ai::Ai;
    use platform::ai::{Anthropic, Client};

    fn reply(summaries: serde_json::Value) -> Response {
        let text = json!({ "summaries": summaries });
        axum::Json(json!({
            "model": "claude-sonnet-5", "stop_reason": "end_turn",
            "content": [{ "type": "text", "text": text.to_string() }],
            "usage": { "input_tokens": 100, "output_tokens": 20 }
        }))
        .into_response()
    }

    let runtime = testkit::runtime_pool(&db, 6).await;
    let shop = testkit::storefront::shop(&runtime, "retried-alone").await;
    let other = testkit::catalog::product(&runtime, shop.tenant, "OTHER", 1)
        .await
        .id;
    let mut products = [(shop.product, "Product TEE"), (other, "Product OTHER")];
    products.sort();
    let [(invalid, _), (failing, failing_name)] = products;
    for (product, _) in products {
        verified_reviews(&runtime, shop.tenant, product, 5).await;
    }
    if let Fails::Store = fails {
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE SEQUENCE public.summary_store_failures;
             CREATE FUNCTION public.fail_first_summary_store() RETURNS trigger
                 LANGUAGE plpgsql SECURITY DEFINER AS $$
             BEGIN
                 IF NEW.product_id = '{failing}'
                    AND nextval('public.summary_store_failures') = 1 THEN
                     RAISE EXCEPTION 'injected summary store failure';
                 END IF;
                 RETURN NEW;
             END
             $$;
             CREATE TRIGGER fail_first_summary_store BEFORE INSERT ON review_summaries
                 FOR EACH ROW EXECUTE FUNCTION public.fail_first_summary_store();"
        )))
        .execute(&db)
        .await
        .unwrap();
    }

    let invalid_calls = Arc::new(AtomicU32::new(0));
    let failing_calls = Arc::new(AtomicU32::new(0));
    let app = axum::Router::new().route(
        "/v1/messages",
        axum::routing::post({
            let (invalid_calls, failing_calls) = (invalid_calls.clone(), failing_calls.clone());
            move |body: String| {
                let (invalid_calls, failing_calls) = (invalid_calls.clone(), failing_calls.clone());
                async move {
                    if !body.contains(failing_name) {
                        invalid_calls.fetch_add(1, Ordering::SeqCst);
                        return reply(json!([]));
                    }
                    let first = failing_calls.fetch_add(1, Ordering::SeqCst) == 0;
                    if first && matches!(fails, Fails::Call) {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    reply(json!([
                        { "locale": "cs", "summary": "Dobré." },
                        { "locale": "sk", "summary": "Dobré." }
                    ]))
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = Anthropic::new(&url, "sk-test".into(), Duration::from_secs(10), 0).unwrap();
    let mut extra = worker::handlers::Extra::disabled().unwrap();
    extra.ai = Ai::fake_with_client(Some(Client::Anthropic(Arc::new(client))));

    switch_review_summaries(&runtime, shop.tenant, true).await;
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            extra,
        ),
        fast_config(),
    );
    drain(&db, &runtime, shop.tenant).await;
    stop.send(true).unwrap();
    task.await.unwrap();
    assert_eq!(
        (
            summarized(&runtime, shop.tenant).await.0,
            invalid_calls.load(Ordering::SeqCst),
            failing_calls.load(Ordering::SeqCst)
        ),
        (
            vec![(failing, "cs".to_owned()), (failing, "sk".to_owned())],
            1,
            2
        ),
        "only the failing product {failing} is called again, not {invalid}"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_tenants_with_alt_texts_switched_on_queue_alt_text_jobs(db: PgPool) {
    use commerce::ai::settings::{self, AiSettingsChange};

    let runtime = testkit::runtime_pool(&db, 4).await;
    let off = testkit::storefront::shop(&runtime, "off").await;
    let on = testkit::storefront::shop(&runtime, "on").await;
    let mut tx = platform::db::tenant_tx(&runtime, on.tenant).await.unwrap();
    settings::put(
        &mut tx,
        "owner",
        &AiSettingsChange {
            review_summaries: Some(false),
            alt_texts: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let (off_asset, on_asset) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
    for (tenant, asset) in [(off.tenant, off_asset), (on.tenant, on_asset)] {
        let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
        queue::publish(&mut *tx, "asset.ready", &json!({ "asset_id": asset }))
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    while outbox::dispatch_batch(&runtime).await.unwrap() > 0 {}
    let jobs: Vec<(Option<uuid::Uuid>, serde_json::Value)> = sqlx::query_as(
        "SELECT DISTINCT tenant_id, payload FROM queue.jobs WHERE kind = 'ai.alt_text'
         ORDER BY payload",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(
        jobs,
        vec![
            (Some(on.tenant), json!({ "asset_id": on_asset })),
            (Some(on.tenant), json!({ "product_id": on.product })),
        ]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn image_events_queue_and_run_alt_text_jobs(db: PgPool) {
    use commerce::ai::fields::product_input;
    use commerce::ai::settings::{self, AiSettingsChange};
    use commerce::catalog::products::{self, ProductMedia};
    use object_store::{ObjectStoreExt, PutPayload, path::Path};

    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "alt").await;
    let storage = testkit::memory_storage();
    let asset = uuid::Uuid::now_v7();
    let key = format!("media/{}/{asset}/a.webp", shop.tenant);
    storage
        .public
        .put(&Path::from(key.as_str()), PutPayload::from_static(b"RIFF"))
        .await
        .unwrap();
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    settings::put(
        &mut tx,
        "owner",
        &AiSettingsChange {
            review_summaries: Some(false),
            alt_texts: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO assets (id, tenant_id, status, key, variants) VALUES ($1, $2, 'ready', $3, $4)",
    )
    .bind(asset)
    .bind(shop.tenant)
    .bind(format!("originals/{}/{asset}", shop.tenant))
    .bind(json!([{"width": 1024, "height": 768, "format": "webp", "key": key, "bytes": 4}]))
    .execute(&mut *tx)
    .await
    .unwrap();
    let mut input = product_input(&products::get(&mut tx, shop.product).await.unwrap());
    input.media = vec![ProductMedia {
        asset_id: asset,
        variant_sku: None,
        alt_i18n: Default::default(),
    }];
    products::replace(&mut tx, "clerk", shop.product, &input)
        .await
        .unwrap();
    queue::publish(&mut *tx, "asset.ready", &json!({ "asset_id": asset }))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    while outbox::dispatch_batch(&runtime).await.unwrap() > 0 {}
    let jobs: Vec<(serde_json::Value, i32)> = sqlx::query_as(
        "SELECT DISTINCT payload, max_attempts FROM queue.jobs WHERE kind = 'ai.alt_text'
         ORDER BY payload",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(
        jobs,
        vec![
            (json!({ "asset_id": asset }), 3),
            (json!({ "product_id": shop.product }), 3),
        ]
    );

    let ids: Vec<i64> = sqlx::query_scalar(
        "UPDATE queue.jobs SET run_at = now() WHERE kind = 'ai.alt_text' RETURNING id",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            storage,
            testkit::dead_meili(),
            None,
            None,
            worker::handlers::Extra::disabled().unwrap(),
        ),
        fast_config(),
    );
    for id in ids {
        wait_for_status(&db, id, "done").await;
    }
    stop.send(true).unwrap();
    task.await.unwrap();
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    let alt = products::get(&mut tx, shop.product).await.unwrap().media[0]
        .alt_i18n
        .clone();
    assert_eq!(
        alt.into_iter().collect::<Vec<_>>(),
        [
            ("cs".to_owned(), "[cs] Product TEE".to_owned()),
            ("sk".to_owned(), "[sk] Product TEE".to_owned()),
        ]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn switching_alt_texts_off_stops_model_calls_for_the_remaining_images(db: PgPool) {
    use commerce::ai::fields::product_input;
    use commerce::ai::settings::{self, AiSettingsChange};
    use commerce::ai::{Ai, alt_text};
    use commerce::catalog::products::{self, ProductMedia};
    use object_store::{ObjectStoreExt, PutPayload, path::Path};
    use platform::ai::{Anthropic, Client};

    async fn switch(runtime: &PgPool, tenant: uuid::Uuid, on: bool) {
        let mut tx = platform::db::tenant_tx(runtime, tenant).await.unwrap();
        settings::put(
            &mut tx,
            "owner",
            &AiSettingsChange {
                alt_texts: Some(on),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "alt-off").await;
    switch(&runtime, shop.tenant, true).await;

    let storage = testkit::memory_storage();
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    let mut input = product_input(&products::get(&mut tx, shop.product).await.unwrap());
    for _ in 0..3 {
        let asset = uuid::Uuid::now_v7();
        let key = format!("media/{}/{asset}/a.webp", shop.tenant);
        storage
            .public
            .put(&Path::from(key.as_str()), PutPayload::from_static(b"RIFF"))
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO assets (id, tenant_id, status, key, variants)
             VALUES ($1, $2, 'ready', $3, $4)",
        )
        .bind(asset)
        .bind(shop.tenant)
        .bind(format!("originals/{}/{asset}", shop.tenant))
        .bind(json!([{"width": 1024, "height": 768, "format": "webp", "key": key, "bytes": 4}]))
        .execute(&mut *tx)
        .await
        .unwrap();
        input.media.push(ProductMedia {
            asset_id: asset,
            variant_sku: None,
            alt_i18n: Default::default(),
        });
    }
    products::replace(&mut tx, "clerk", shop.product, &input)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let calls = Arc::new(AtomicU32::new(0));
    let app = axum::Router::new().route(
        "/v1/messages",
        axum::routing::post({
            let (calls, runtime, tenant) = (calls.clone(), runtime.clone(), shop.tenant);
            move || {
                let (calls, runtime) = (calls.clone(), runtime.clone());
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    switch(&runtime, tenant, false).await;
                    let text = json!({ "cs": "Modré tričko", "sk": "Modré tričko" });
                    axum::Json(json!({
                        "model": "claude-sonnet-5", "stop_reason": "end_turn",
                        "content": [{ "type": "text", "text": text.to_string() }],
                        "usage": { "input_tokens": 100, "output_tokens": 20 }
                    }))
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = Anthropic::new(&url, "sk-test".into(), Duration::from_secs(10), 0).unwrap();
    let mut extra = worker::handlers::Extra::disabled().unwrap();
    extra.ai = Ai::fake_with_client(Some(Client::Anthropic(Arc::new(client))));

    let mut job = NewJob::new(alt_text::JOB, json!({ "product_id": shop.product }));
    job.queue = alt_text::QUEUE;
    job.tenant_id = Some(shop.tenant);
    let id = queue::enqueue(&runtime, &job).await.unwrap();
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(storage, testkit::dead_meili(), None, None, extra),
        fast_config(),
    );
    wait_for_status(&db, id, "done").await;
    stop.send(true).unwrap();
    task.await.unwrap();

    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "no model call after the switch went off"
    );
    runtime.close().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn insights_fan_out_once_a_day_to_every_tenant(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let (a, _) = testkit::tenant(&runtime, "ins-a").await;
    let (b, _) = testkit::tenant(&runtime, "ins-b").await;
    let cron_job = |slot: i64| {
        let mut job = NewJob::new("insights.run", json!({ "slot": slot }));
        job.idempotency_key = Some(format!("cron:insights.run:{slot}"));
        job
    };
    let tenant_jobs =
        async || -> Vec<(i64, Option<uuid::Uuid>, Option<String>, serde_json::Value)> {
            sqlx::query_as(
                "SELECT id, tenant_id, idempotency_key, payload FROM queue.jobs
             WHERE kind = 'insights.run' AND tenant_id IS NOT NULL ORDER BY tenant_id",
            )
            .fetch_all(&db)
            .await
            .unwrap()
        };
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            worker::handlers::Extra::disabled().unwrap(),
        ),
        fast_config(),
    );
    let three = queue::enqueue(&runtime, &cron_job(24 * 20_000 + 3))
        .await
        .unwrap();
    wait_for_status(&db, three, "done").await;
    assert_eq!(
        tenant_jobs().await,
        vec![],
        "nothing fans out before 04:00 UTC"
    );
    let five = queue::enqueue(&runtime, &cron_job(24 * 20_000 + 5))
        .await
        .unwrap();
    wait_for_status(&db, five, "done").await;
    assert_eq!(
        tenant_jobs().await.len(),
        2,
        "a slot after a missed 04:00 still fans out"
    );
    let four = queue::enqueue(&runtime, &cron_job(24 * 20_000 + 4))
        .await
        .unwrap();
    wait_for_status(&db, four, "done").await;
    let mut tenants = [a, b];
    tenants.sort();
    let jobs = tenant_jobs().await;
    assert_eq!(
        jobs.iter()
            .map(|j| (j.1, j.2.clone(), j.3.clone()))
            .collect::<Vec<_>>(),
        tenants
            .iter()
            .map(|t| (
                Some(*t),
                Some(format!("insights.run:{t}:2024-10-03")),
                json!({ "day": "2024-10-03" })
            ))
            .collect::<Vec<_>>(),
        "the slot of 2024-10-04 04:00 UTC runs the day before"
    );
    for j in &jobs {
        wait_for_status(&db, j.0, "done").await;
    }
    for payload in [json!({}), json!({ "day": "yesterday" })] {
        let mut bad = NewJob::new("insights.run", payload);
        bad.tenant_id = Some(a);
        let bad = queue::enqueue(&runtime, &bad).await.unwrap();
        wait_for_status(&db, bad, "dead").await;
    }
    stop.send(true).unwrap();
    task.await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn insights_runs_for_days_before_yesterday_do_nothing(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let (tenant, _) = testkit::tenant(&runtime, "ins-stale").await;
    let yesterday = chrono::Utc::now().date_naive() - chrono::Days::new(1);
    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    let signal: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO insight_signals (tenant_id, id, kind, subject, detection, score,
                                      first_detected_on, last_detected_on)
         VALUES ($1, gen_random_uuid(), 'slow_page', 'home:LCP',
                 '{\"kind\": \"slow_page\", \"template\": \"home\", \"metric\": \"LCP\",
                   \"p75\": 4000.0, \"samples\": 80, \"requests\": 2000}', 30, $2, $2)
         RETURNING id",
    )
    .bind(tenant)
    .bind(yesterday - chrono::Days::new(5))
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let status = async || -> String {
        let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
        let s = sqlx::query_scalar("SELECT status FROM insight_signals WHERE id = $1")
            .bind(signal)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        s
    };
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            worker::handlers::Extra::disabled().unwrap(),
        ),
        fast_config(),
    );
    let stale = queue::enqueue(
        &runtime,
        &commerce::insights::job(tenant, yesterday - chrono::Days::new(1)),
    )
    .await
    .unwrap();
    wait_for_status(&db, stale, "done").await;
    assert_eq!(
        status().await,
        "open",
        "a run older than yesterday changes nothing"
    );
    let fresh = queue::enqueue(&runtime, &commerce::insights::job(tenant, yesterday))
        .await
        .unwrap();
    wait_for_status(&db, fresh, "done").await;
    assert_eq!(
        status().await,
        "resolved",
        "yesterday's run resolves what it no longer sees"
    );
    stop.send(true).unwrap();
    task.await.unwrap();
}

fn staff_mail_handlers(smtp: &testkit::smtp::FakeSmtp) -> Handlers {
    worker::handlers::all(
        testkit::memory_storage(),
        testkit::dead_meili(),
        Some(smtp.mailer()),
        None,
        worker::handlers::Extra::disabled().unwrap(),
    )
}

async fn order_created(runtime: &PgPool, tenant: uuid::Uuid, order: uuid::Uuid) {
    let mut tx = platform::db::tenant_tx(runtime, tenant).await.unwrap();
    queue::publish(
        &mut *tx,
        commerce::orders::CREATED_EVENT,
        &json!({ "order_id": order }),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_order_emails_the_owner_once_without_the_customers_contact(db: PgPool) {
    use testkit::smtp::{FakeSmtp, Mode};

    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "order-mail").await;
    testkit::staff(&runtime, shop.tenant, "owner", "owner").await;
    testkit::staff(&runtime, shop.tenant, "clerk", "staff").await;
    let order =
        testkit::storefront::raw_order(&runtime, &shop, shop.cz, "CZK", 25_800, 2, "confirmed")
            .await;
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    sqlx::query("UPDATE orders SET shipping_method_snapshot = $2 WHERE id = $1")
        .bind(order)
        .bind(json!({ "id": order, "carrier": "ppl", "name": "Balikovna", "price_minor": 0 }))
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let smtp = FakeSmtp::start(Mode::Accept).await;
    let (stop, task) = start(&runtime, staff_mail_handlers(&smtp), fast_config());
    order_created(&runtime, shop.tenant, order).await;
    drain(&db, &runtime, shop.tenant).await;
    order_created(&runtime, shop.tenant, order).await;
    drain(&db, &runtime, shop.tenant).await;
    stop.send(true).unwrap();
    task.await.unwrap();

    let sent = smtp.received();
    assert_eq!(sent.len(), 1, "one email for the owner, none for the clerk");
    let mail = &sent[0];
    assert!(mail.contains("To: owner@example.test"));
    for part in ["Balikovna", "Tri=C4=8Dko", &format!("/orders/{order}")] {
        assert!(mail.replace("=\r\n", "").contains(part), "{part}: {mail}");
    }
    assert!(!mail.contains("buyer@example.com"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn low_stock_is_emailed_once_on_a_prague_morning(db: PgPool) {
    use testkit::smtp::{FakeSmtp, Mode};

    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "stock-mail").await;
    testkit::staff(&runtime, shop.tenant, "owner", "owner").await;
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    commerce::staff_mail::set_low_stock_limit(&mut tx, "owner", Some(20))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let smtp = FakeSmtp::start(Mode::Accept).await;
    let (stop, task) = start(&runtime, staff_mail_handlers(&smtp), fast_config());
    for (hour, emails) in [(4, 0), (5, 1), (6, 1)] {
        let at = Utc.with_ymd_and_hms(2026, 7, 1, hour, 0, 0).unwrap();
        let slot = at.timestamp() / 3600;
        let cron = NewJob::new(
            commerce::staff_mail::STOCK_SWEEP_JOB,
            json!({ "slot": slot }),
        );
        let id = queue::enqueue(&runtime, &cron).await.unwrap();
        wait_for_status(&db, id, "done").await;
        drain(&db, &runtime, shop.tenant).await;
        assert_eq!(smtp.received().len(), emails, "{hour}:00 UTC");
    }
    stop.send(true).unwrap();
    task.await.unwrap();
    assert!(smtp.received()[0].contains("TEE-1"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_added_domain_is_checked_by_itself(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 5).await;
    let (tenant, market) = testkit::tenant(&runtime, "demo").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dns = format!("http://{}/", listener.local_addr().unwrap());
    let no_records = axum::Router::new().fallback(|| async { r#"{"Status":3}"# });
    tokio::spawn(async move { axum::serve(listener, no_records).await.unwrap() });
    let vars = move |name: &str| match name {
        "DOMAIN_CNAME_TARGET" => Some("shops.platform.test".to_owned()),
        "DNS_QUERY_URL" => Some(dns.clone()),
        _ => None,
    };
    let cfg =
        platform::config::DomainConfig::from_lookup(&vars, platform::config::AppEnv::Prod).unwrap();
    let extra = worker::handlers::Extra::disabled().unwrap();
    let checker = commerce::domain_checks::Checker::new(cfg.clone(), extra.fetch.clone()).unwrap();

    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    commerce::tenancy::add_market_domain(&mut tx, "u1", market, "www.lnen.example", false)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            worker::handlers::Extra {
                domains: Some(checker),
                ..extra
            },
        ),
        fast_config(),
    );
    let first: i64 = sqlx::query_scalar("SELECT min(id) FROM queue.jobs WHERE kind = $1")
        .bind(commerce::domain_checks::JOB)
        .fetch_one(&db)
        .await
        .unwrap();
    wait_for_status(&db, first, "done").await;
    stop.send(true).unwrap();
    task.await.unwrap();

    let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
    let shown = commerce::tenancy::domains(&mut tx, &cfg).await.unwrap();
    let missing = commerce::domain_checks::RecordStatus::Missing;
    assert!(shown[0].records.iter().all(|r| r.status == missing));
    assert!(shown[0].next_check_at > shown[0].checked_at);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_whose_turn_it_is_reads_search_console_once(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let (due, market) = testkit::tenant(&runtime, "due").await;
    let (later, _) = testkit::tenant(&runtime, "later").await;
    let google = axum::Router::new()
        .route(
            "/token",
            axum::routing::post(|| async { axum::Json(json!({ "access_token": "t" })) }),
        )
        .fallback(|| async { axum::Json(json!({ "rows": [] })) });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, google).await.unwrap() });
    let env = move |key: &str| match key {
        "SEARCH_CONSOLE_EMAIL" => Some("reader@platform.example".to_owned()),
        "SEARCH_CONSOLE_PRIVATE_KEY" => {
            Some(include_str!("../../../../fixtures/search-console/test-key.pem").to_owned())
        }
        "SEARCH_CONSOLE_API_URL" => Some(base.clone()),
        "SEARCH_CONSOLE_TOKEN_URL" => Some(format!("{base}/token")),
        _ => None,
    };
    let config =
        platform::config::SearchConsoleConfig::from_lookup(&env, platform::config::AppEnv::Dev);
    let config = config.unwrap().unwrap();
    sqlx::query(
        "INSERT INTO platform.domains (hostname, tenant_id, market_id, verified_at)
         VALUES ('due.example', $1, $2, now())",
    )
    .bind(due)
    .bind(market)
    .execute(&db)
    .await
    .unwrap();
    for (tenant, property, next) in [
        (due, "https://due.example/", "-1 minute"),
        (later, "https://later.example/", "1 hour"),
    ] {
        let mut tx = platform::db::tenant_tx(&runtime, tenant).await.unwrap();
        sqlx::query(
            "INSERT INTO search_console_connections (tenant_id, property, next_read_at)
             VALUES ($1, $2, now() + $3::interval)",
        )
        .bind(tenant)
        .bind(property)
        .bind(next)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    let mut extra = worker::handlers::Extra::disabled().unwrap();
    extra.search_console = Some(commerce::search_console::SearchConsole::new(&config).unwrap());
    let sweep = |at: i64| {
        let mut job = NewJob::new(commerce::search_console::DUE_JOB, json!({ "slot": at }));
        job.idempotency_key = Some(format!("test:{at}"));
        job
    };
    let first = queue::enqueue(&runtime, &sweep(1)).await.unwrap();
    let (stop, task) = start(
        &runtime,
        worker::handlers::all(
            testkit::memory_storage(),
            testkit::dead_meili(),
            None,
            None,
            extra,
        ),
        fast_config(),
    );
    wait_for_status(&db, first, "done").await;
    let reads = async || -> Vec<(i64, uuid::Uuid)> {
        sqlx::query_as("SELECT id, tenant_id FROM queue.jobs WHERE kind = $1 ORDER BY id")
            .bind(commerce::search_console::READ_JOB)
            .fetch_all(&db)
            .await
            .unwrap()
    };
    let queued = reads().await;
    assert_eq!(queued.iter().map(|r| r.1).collect::<Vec<_>>(), [due]);
    wait_for_status(&db, queued[0].0, "done").await;
    let mut tx = platform::db::tenant_tx(&runtime, due).await.unwrap();
    let (worked, waits): (bool, bool) = sqlx::query_as(
        "SELECT last_read_at IS NOT NULL AND problem IS NULL,
                next_read_at > now() + interval '23 hours'
         FROM search_console_connections",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert!(worked && waits);
    let second = queue::enqueue(&runtime, &sweep(2)).await.unwrap();
    wait_for_status(&db, second, "done").await;
    assert_eq!(reads().await.len(), 1);
    stop.send(true).unwrap();
    task.await.unwrap();
}
